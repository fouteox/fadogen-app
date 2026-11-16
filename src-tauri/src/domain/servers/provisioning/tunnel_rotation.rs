//! Cloudflare tunnel-token rotation for a provisioned, tunneled server after a
//! member removal, the tunnel counterpart of [`super::key_rotation`].
//!
//! A removed member already decrypted the server's `tunnel_token` (the connector
//! credential). With it they can register a connector to that tunnel and route
//! `ssh.<zone>` traffic to themselves, so the token must be rotated by replacing
//! the whole tunnel: create a fresh tunnel (new id + token) → swap the on-target
//! connector to the new token → repoint the (stable) hostname's DNS at the new
//! tunnel → verify → delete the old tunnel.
//!
//! **Why this is harder than SSH-key rotation.** On a tunneled server the public
//! SSH port is CLOSED; the only way in is `connect_via` through the tunnel. The
//! connector is a rootless Unit under `deploy` (ADR 0005) whose token lives in a
//! podman secret: the swap replaces the secret and restarts the Unit, the
//! instant the old connector stops, the session the swap rides on collapses. So
//! the swap is launched **detached** from the SSH session (a transient
//! `systemd-run` unit, a PID-1 child immune to the session teardown) with an
//! **in-script rollback** to the old token, and the app proves the new tunnel is
//! live out-of-band (the CF connections API, then a fresh `connect_via`) before
//! repointing DNS and deleting the old tunnel.
//!
//! This module owns the on-target swap and the verifications; the ordered cutover
//! plan + blob persistence live in `commands/provisioning.rs::rotate_tunnel_phase`,
//! mirroring how `key_rotation` pairs with `rotate_server_inner`.

use std::time::Duration;

use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;

use super::model::ProvisioningEvent;
use super::post_provision;
use super::service::ADMIN_USER;
use super::service::REMOTE_ROOT;
use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::domain::integrations::providers::cloudflare;
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::teams::model::Server;
use crate::infra::error::InfraError;
use crate::shared::shell::Script;

/// Keep polling the Cloudflare connections API for this long while waiting for the
/// freshly swapped connector to register at the edge before repointing DNS.
const AWAIT_CONNECTOR_DEADLINE: Duration = Duration::from_secs(120);

/// Delay between connector-registration polls.
const CONNECT_RETRY_DELAY: Duration = Duration::from_secs(5);

/// A step in the anti-lockout tunnel-rotation cutover, ordered so the old tunnel
/// is only ever destroyed after a fresh `connect_via` through the **new** tunnel
/// has succeeded, and every connector-disrupting step is issued while the server
/// is still reachable. Extracted as data so the safety-critical ordering is
/// unit-testable without any network I/O (mirrors
/// [`super::service::FirstRunStep`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelRotationStep {
    /// Create a replacement tunnel (new id + connector token) via the CF API,
    /// additive, the old tunnel keeps serving.
    CreateNewTunnel,
    /// Persist the new id/token into the blob, capturing the old ones as
    /// `previous_*`, the crash anchor that makes a resumed cutover deterministic.
    PersistNewTunnel,
    /// Swap the on-target connector to the new token (detached, rollback-on-fail).
    SwapConnector,
    /// Confirm the new connector registered at the edge (CF connections API),
    /// **before** moving any traffic to it.
    AwaitNewConnector,
    /// Repoint the stable hostname's DNS CNAME at the new tunnel, the
    /// security-critical cutover.
    RepointDns,
    /// Prove privileged access works through the new tunnel (fresh `connect_via`).
    VerifyNewTunnel,
    /// Delete the old tunnel, fully invalidating its token (best-effort).
    DeleteOldTunnel,
}

/// The ordered cutover plan for a fresh tunnel rotation, driven step-by-step by
/// the orchestrator (`rotate_tunnel_phase`) so the anti-lockout order lives in one
/// place. `DeleteOldTunnel` is always last and `VerifyNewTunnel` precedes it, so a
/// failed verification (the orchestration short-circuits on the first error)
/// destroys nothing and leaves the server reachable for a retry. The generation is
/// settled by the caller only *after* this whole plan succeeds, so a successful
/// settle implies a verified cutover.
pub fn tunnel_rotation_steps() -> Vec<TunnelRotationStep> {
    use TunnelRotationStep::*;
    vec![
        CreateNewTunnel,
        PersistNewTunnel,
        SwapConnector,
        AwaitNewConnector,
        RepointDns,
        VerifyNewTunnel,
        DeleteOldTunnel,
    ]
}

/// Name of the podman secret the connector Unit reads its token from. Shared
/// with `cloudflared_secret_name` in the Ansible role that creates the secret;
/// the sync is enforced by `connector_secret_name_matches_the_ansible_role`.
const CONNECTOR_SECRET_NAME: &str = "cloudflared-token";

/// The connector's Quadlet-generated user service under `deploy`.
const CONNECTOR_UNIT: &str = "cloudflared.service";

/// The swap script: tries the new token, rolls back to the old one when the
/// connector never goes active with it, and records which in `RESULT_FILE`.
const SWAP: &str = r#"set -u
exec 9>"$LOCK_FILE"
flock -n 9 || exit 0
new_token=$(cat "$NEW_TOKEN_FILE")
old_token=$(cat "$OLD_TOKEN_FILE")
uid=$(id -u "$DEPLOY_USER")
swap() {
  printf '%s' "$1" | runuser -u "$DEPLOY_USER" -- env "XDG_RUNTIME_DIR=/run/user/$uid" \
    podman secret create --replace "$SECRET_NAME" - >/dev/null 2>&1 \
  && timeout 120 runuser -u "$DEPLOY_USER" -- env "XDG_RUNTIME_DIR=/run/user/$uid" \
    systemctl --user restart "$CONNECTOR_UNIT" >/dev/null 2>&1
}
if swap "$new_token"
then
  printf '%s' ok > "$RESULT_FILE"
else
  swap "$old_token" || true
  printf '%s' rolledback > "$RESULT_FILE"
fi
rm -f -- "$NEW_TOKEN_FILE" "$OLD_TOKEN_FILE""#;

/// Builds the self-contained shell script that swaps the connector Unit to the
/// new token, rolling back to the old token if the new one never goes active.
///
/// It is uploaded to the target and launched by a detached `systemd-run` unit
/// (running as root), so it survives the SSH session dying the instant the
/// restart stops the old connector. A swap replaces the deploy user's podman
/// secret in place (fed through stdin) and restarts the Unit as `deploy`; the
/// restart recreates the container, which re-reads the env secret, and blocks
/// until the Unit is active, with `Notify=true` that means the Cloudflare
/// connection is up, so the blocking restart doubles as the success check (an
/// invalid token leaves the start job failed, never "active" idle). A
/// non-blocking `flock` serializes concurrent swaps (a second one bails rather
/// than interleaving), and the in-script rollback guarantees the host always
/// ends with exactly one live connector, new on success, old on failure. The
/// tokens are read from 0600 files (referenced by absolute path, since the unit
/// runs with no fixed cwd), never passed on this script's argv, and every
/// path is a variable of the script.
fn swap_script(
    new_token_path: &str,
    old_token_path: &str,
    result_path: &str,
    lock_path: &str,
) -> Result<Script> {
    let mut script = Script::new();
    script
        .var("NEW_TOKEN_FILE", new_token_path)?
        .var("OLD_TOKEN_FILE", old_token_path)?
        .var("RESULT_FILE", result_path)?
        .var("LOCK_FILE", lock_path)?
        .var("DEPLOY_USER", super::service::MANAGED_USER)?
        .var("SECRET_NAME", CONNECTOR_SECRET_NAME)?
        .var("CONNECTOR_UNIT", CONNECTOR_UNIT)?;
    script.line(SWAP);
    Ok(script)
}

/// Launches the uploaded swap script `SWAP_SCRIPT` in a detached transient
/// unit named after the run.
const LAUNCH: &str = r#"sudo systemd-run --no-block --collect "--unit=fadogen-cf-swap-$RUN_ID" /bin/sh "$SWAP_SCRIPT""#;

/// Launches the detached connector swap and returns as soon as it is enqueued,
/// the session then dies when the old connector stops (expected).
///
/// Connects as `admin` over the **current** (old) tunnel, stages the new/old
/// tokens (0600) and the swap script under the admin home, then fires a
/// `systemd-run --no-block` transient unit that runs the script as a PID-1 child
/// (immune to the SSH session teardown). The launch `exec` completes over the
/// still-live session before `cloudflared service uninstall` runs; a failure to
/// even launch is surfaced (the swap never started, so the old tunnel is intact).
pub async fn swap_connector_detached<F>(
    pool: &SqlitePool,
    server: &Server,
    new_token: &str,
    old_token: &str,
    run_id: &str,
    on_event: &mut F,
) -> Result<()>
where
    F: FnMut(ProvisioningEvent),
{
    let admin_private = server
        .admin_private_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no admin private key".to_string()))?;

    on_event(ProvisioningEvent::Progress(
        "Swapping the Cloudflare tunnel connector…".to_string(),
    ));
    let ssh = post_provision::connect_as(pool, server, ADMIN_USER, admin_private).await?;

    let result = async {
        // The unit runs detached with no fixed cwd, so everything is addressed by
        // absolute path under the admin home.
        let home = {
            let output = ssh.exec(&Script::from_code("echo \"$HOME\"")).await?;
            let home = output.stdout.trim().to_string();
            if !output.success() || home.is_empty() {
                return Err(InfraError::Ssh(
                    "could not resolve the admin home directory".to_string(),
                )
                .into());
            }
            home
        };
        let dir = format!("{home}/{REMOTE_ROOT}");
        let mut mkdir = Script::new();
        mkdir.var("DIR", &dir)?;
        mkdir.line("mkdir -p -- \"$DIR\"");
        ssh.exec(&mkdir).await?;

        let new_path = format!("{dir}/.cf-new-token-{run_id}");
        let old_path = format!("{dir}/.cf-old-token-{run_id}");
        let script_path = format!("{dir}/.cf-swap-{run_id}.sh");
        let result_path = format!("{dir}/.cf-swap-{run_id}.result");
        // A fixed lock path serializes swaps across runs (the unit is per-run).
        let lock_path = format!("{dir}/.cf-swap.lock");

        for (path, contents) in [(&new_path, new_token), (&old_path, old_token)] {
            ssh.upload(path, contents.as_bytes()).await?;
            let chmod = ssh.exec(&super::transfer::make_private(path)?).await?;
            if !chmod.success() {
                return Err(InfraError::Ssh(format!(
                    "failed to secure the connector token file (exit {})",
                    chmod.exit_code
                ))
                .into());
            }
        }

        let script = swap_script(&new_path, &old_path, &result_path, &lock_path)?;
        ssh.upload(&script_path, &script.render()).await?;

        // `--no-block` returns the instant the job is enqueued, so this exec
        // completes over the still-live session before the swap collapses it;
        // `--collect` GCs the transient unit so a retry re-runs cleanly. `admin`
        // has passwordless sudo, so no tty/become password is needed.
        let mut launch = Script::new();
        launch
            .var("RUN_ID", run_id)?
            .var("SWAP_SCRIPT", &script_path)?;
        launch.line(LAUNCH);
        let launch = ssh.exec(&launch).await?;
        if !launch.success() {
            return Err(InfraError::Ssh(format!(
                "failed to launch the connector swap (exit {}): {}",
                launch.exit_code,
                launch.stderr.trim()
            ))
            .into());
        }
        Ok(())
    }
    .await;

    // The session may already be gone (the swap can race ahead of disconnect);
    // that is expected and never an error on its own.
    let _ = ssh.disconnect().await;
    result
}

/// Polls the Cloudflare connections API until `new_tunnel_id` has a live connector
/// (proving the swap reached the edge) or the deadline elapses. Honors `cancel`.
///
/// This gates the DNS repoint on a confirmed-live new connector, so the stable
/// hostname is never pointed at an empty tunnel (which would strand the server).
pub async fn await_new_connector(
    creds: &IntegrationCredentials,
    new_tunnel_id: &str,
    cancel: &CancellationToken,
    on_event: &mut impl FnMut(ProvisioningEvent),
) -> Result<()> {
    on_event(ProvisioningEvent::Progress(
        "Waiting for the new tunnel connector to come online…".to_string(),
    ));
    let deadline = tokio::time::Instant::now() + AWAIT_CONNECTOR_DEADLINE;
    loop {
        match cloudflare::tunnel_has_active_connection(creds, new_tunnel_id).await {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            // A transient API error shouldn't abort the wait; retry until the
            // deadline, then surface it.
            Err(e) if tokio::time::Instant::now() >= deadline => {
                return Err(ServerError::from(e));
            }
            Err(_) => {}
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(InfraError::Ssh(
                "the new tunnel connector did not come online in time".to_string(),
            )
            .into());
        }
        tokio::select! {
            () = cancel.cancelled() => {
                return Err(InfraError::Ssh(
                    "tunnel rotation cancelled while waiting for the new connector".to_string(),
                )
                .into());
            }
            () = tokio::time::sleep(CONNECT_RETRY_DELAY) => {}
        }
    }
}

/// Proves privileged access works through the server's tunnel: a fresh
/// `connect_via` as `admin` on the stable hostname, retried until the edge has
/// propagated. Reuses [`super::service::verify_admin_via_tunnel`]. Used after the
/// DNS repoint to confirm the full new path (DNS → new tunnel → new connector →
/// host sshd) before anything is destroyed.
pub async fn verify_tunnel(
    pool: &SqlitePool,
    server: &Server,
    cancel: &CancellationToken,
) -> Result<()> {
    let tunnel = server
        .tunnel
        .as_ref()
        .ok_or_else(|| ServerError::Validation("server has no tunnel to verify".to_string()))?;
    let admin_private = server
        .admin_private_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no admin private key".to_string()))?;
    super::service::verify_admin_via_tunnel(
        pool,
        &server.id,
        &tunnel.ssh_hostname(),
        admin_private,
        cancel,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cutover ordering is the anti-lockout guarantee: the old tunnel is
    /// destroyed only after the new tunnel is verified, and the verification
    /// itself follows a confirmed-live new connector and the DNS cutover. The
    /// orchestration short-circuits on the first error, so asserting the plan order
    /// asserts that a failed verify never reaches `DeleteOldTunnel` (and the caller
    /// settles the generation only after the whole plan succeeds, so a settle
    /// implies a verified cutover). Mirrors `first_run_hardening_is_always_last`.
    #[test]
    fn delete_old_tunnel_is_last_and_follows_verification() {
        use TunnelRotationStep::*;
        let steps = tunnel_rotation_steps();
        let pos = |target: TunnelRotationStep| {
            steps
                .iter()
                .position(|s| *s == target)
                .expect("step present")
        };

        assert_eq!(
            pos(DeleteOldTunnel),
            steps.len() - 1,
            "the old tunnel must be deleted last of all"
        );
        // Persist before the destructive swap → a crashed swap is resumable.
        assert!(pos(PersistNewTunnel) < pos(SwapConnector));
        // The connector must be confirmed live before any traffic is moved to it,
        // which must precede the verification, which gates all destruction.
        assert!(pos(SwapConnector) < pos(AwaitNewConnector));
        assert!(pos(AwaitNewConnector) < pos(RepointDns));
        assert!(pos(RepointDns) < pos(VerifyNewTunnel));
        assert!(pos(VerifyNewTunnel) < pos(DeleteOldTunnel));
    }

    /// The secret name exists in two worlds, this swap script and the Ansible
    /// role that creates the secret at provisioning. A drift would make every
    /// rotation swap fail (and roll back), so the sync is enforced here rather
    /// than trusted to a comment.
    #[test]
    fn connector_secret_name_matches_the_ansible_role() {
        let defaults = super::super::assets::bundle()
            .into_iter()
            .find(|f| f.relative_path == "roles/cloudflared/defaults/main.yml")
            .expect("cloudflared defaults present in the bundle");
        let contents = String::from_utf8_lossy(defaults.contents);
        assert!(
            contents.contains(&format!("cloudflared_secret_name: {CONNECTOR_SECRET_NAME}")),
            "the Ansible role must pin the same secret name as the swap script"
        );
    }

    /// The swap script keeps the public SSH port closed: it only ever touches the
    /// connector Unit and its secret, never a firewall/hardening playbook. (The
    /// rotation reaches the server exclusively through the tunnel.)
    #[test]
    fn swap_script_only_touches_the_connector() {
        assert!(!SWAP.contains("firewall"));
        assert!(!SWAP.contains("provision-server"));
        assert!(!SWAP.contains("prepare-ssh"));
        assert!(!SWAP.contains("iptables"));
        // The host-service era is over: the connector is a rootless Unit under
        // deploy (ADR 0005), so the host `cloudflared service` verbs must never
        // reappear here.
        assert!(!SWAP.contains("cloudflared service"));
    }

    /// The script swaps to the new token and, on failure, rolls back to the old
    /// one, guaranteeing exactly one live connector either way. A swap in the
    /// Unit world replaces the deploy user's podman secret and restarts the
    /// connector Unit; `Notify=true` makes the blocking restart the success
    /// check (the Unit is only active once the Cloudflare connection is up).
    #[test]
    fn swap_script_replaces_the_secret_and_rolls_back_to_old() {
        // The secret is replaced in place (same name the Unit references) and fed
        // through stdin, never argv.
        assert!(SWAP.contains("podman secret create --replace \"$SECRET_NAME\" -"));
        // The restart recreates the container, which re-reads the env secret; the
        // blocking user-scope restart doubles as the Notify-gated success check.
        assert!(SWAP.contains("systemctl --user restart \"$CONNECTOR_UNIT\""));
        // Everything runs as the deploy user, owner of the rootless Unit.
        assert!(SWAP.contains("runuser -u \"$DEPLOY_USER\""));
        // The new token is tried first; the rollback path re-installs the OLD
        // token, the anti-lockout keystone.
        assert!(SWAP.contains("swap \"$new_token\""));
        assert!(SWAP.contains("swap \"$old_token\""));
        // Serialized so a second swap bails instead of interleaving.
        assert!(SWAP.contains("flock -n 9"));
        let script = swap_script("/n", "/o", "/r", "/l").unwrap();
        let rendered = String::from_utf8(script.render()).unwrap();
        assert!(rendered.contains("DEPLOY_USER='deploy'"));
        assert!(rendered.contains("SECRET_NAME='cloudflared-token'"));
        assert!(rendered.contains("CONNECTOR_UNIT='cloudflared.service'"));
    }

    /// Fakes of the tools the swap runs, under `dir/bin`: `runuser` runs the
    /// command after `--`, `podman` stores the secret it reads in
    /// `dir/secret`, and `systemctl` succeeds only when that secret is `good`.
    #[cfg(target_os = "linux")]
    fn fake_tools(dir: &std::path::Path) -> std::path::PathBuf {
        use crate::shared::test_exec::write_executable;
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let secret = dir.join("secret");
        let secret = secret.to_str().unwrap();
        for (name, body) in [
            ("id", "echo 1000".to_string()),
            (
                "runuser",
                "while [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"".to_string(),
            ),
            ("podman", format!("cat > '{secret}'")),
            ("systemctl", format!("[ \"$(cat '{secret}')\" = good ]")),
        ] {
            write_executable(&bin.join(name), &format!("#!/bin/sh\n{body}\n"), 0o700);
        }
        bin
    }

    /// Runs the swap from `dir`, where every path it is given lives in a
    /// directory whose name a shell would read as code.
    #[cfg(target_os = "linux")]
    fn swap(dir: &std::path::Path, new_token: &str) -> (String, String) {
        let bin = fake_tools(dir);
        let files = dir.join("it's $(touch WITNESS) `touch WITNESS`");
        std::fs::create_dir_all(&files).unwrap();
        let path = |name: &str| files.join(name).to_str().unwrap().to_string();
        std::fs::write(path("new"), new_token).unwrap();
        std::fs::write(path("old"), "old $(touch WITNESS)").unwrap();
        let script =
            swap_script(&path("new"), &path("old"), &path("result"), &path("lock")).unwrap();
        let output = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(String::from_utf8(script.render()).unwrap())
            .current_dir(dir)
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
            )
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(!dir.join("WITNESS").exists());
        assert!(!files.join("new").exists() && !files.join("old").exists());
        (
            std::fs::read_to_string(path("result")).unwrap(),
            std::fs::read_to_string(dir.join("secret")).unwrap(),
        )
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_working_new_token_stays_installed() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(swap(dir.path(), "good"), ("ok".into(), "good".into()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_failing_new_token_rolls_back_to_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            swap(dir.path(), "bad"),
            ("rolledback".into(), "old $(touch WITNESS)".into())
        );
    }

    /// The launch hands `systemd-run` the run's unit and the script's path
    /// as one word each.
    #[cfg(unix)]
    #[test]
    fn the_launch_names_the_run_and_the_script() {
        let dir = tempfile::tempdir().unwrap();
        crate::shared::test_exec::write_executable(
            &dir.path().join("sudo"),
            "#!/bin/sh\nfor a do printf '%s\\n' \"$a\"; done\n",
            0o700,
        );
        let mut launch = Script::new();
        launch
            .var("RUN_ID", "r1")
            .unwrap()
            .var("SWAP_SCRIPT", "/home/it's $(id)/.cf-swap-r1.sh")
            .unwrap();
        launch.line(LAUNCH);
        let output = crate::infra::ssh::run_like_a_server(&launch, b"", |command| {
            command.env("PATH", format!("{}:/usr/bin:/bin", dir.path().display()));
        });
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "systemd-run\n--no-block\n--collect\n--unit=fadogen-cf-swap-r1\n/bin/sh\n\
             /home/it's $(id)/.cf-swap-r1.sh\n"
        );
    }
}
