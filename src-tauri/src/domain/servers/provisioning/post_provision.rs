//! Runs Ansible playbooks against an **already-provisioned** server.
//!
//! After the initial provisioning run, root and password auth are disabled and
//! (with a tunnel) the public SSH port is closed. The only remaining way in is
//! the key-only, passwordless-sudo `admin` user, reached directly by key, or
//! through the Cloudflare tunnel via the bundled `cloudflared` when the port is
//! shut. This module reconnects as `admin`, re-uploads the playbook bundle into
//! its home, ensures the Ansible runtime, and runs a playbook.
//!
//! It is the shared foundation for every post-provision operation
//! (re-provisioning, key rotations, future site deployment): each only differs
//! in the playbook and its variables.

use std::collections::BTreeMap;

use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;

use super::model::ProvisioningEvent;
use super::runner;
use super::service::ADMIN_USER;
use super::{assets, bootstrap, known_hosts, transfer};
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::teams::model::Server;
use crate::infra::error::InfraError;
use crate::infra::ssh::{SshAuth, SshClient, SshConfig};
use crate::shared::shell::Script;

/// The variables every playbook that renders the `firewall` role needs to keep
/// the SSH access of the host as it is.
pub fn firewall_vars(sshd_port: u16, tunneled: bool) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("fadogen_sshd_port".to_string(), sshd_port.to_string()),
        ("has_cloudflare_tunnel".to_string(), tunneled.to_string()),
    ])
}

/// A sensitive value written to a 0600 file on the target, never passed on argv.
///
/// `var_name` is set, in the playbook's extra-vars, to the file's **absolute**
/// path on the target, modules like `docker_secret`'s `data_src` resolve paths
/// against their own temp working directory, so a relative path would not work.
pub struct SecretFile {
    /// Path relative to the private per-run bundle directory.
    pub relative_path: String,
    /// File contents.
    pub contents: String,
    /// Extra-var name to set to the file's absolute path on the target.
    pub var_name: String,
}

/// Connects to an already-provisioned `server` as the `admin` user, directly by
/// key, or through the Cloudflare tunnel (`cloudflared access ssh`) when the
/// public SSH port has been closed.
pub(super) async fn connect_admin(pool: &SqlitePool, server: &Server) -> Result<SshClient> {
    let admin_private = server
        .admin_private_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no admin private key".to_string()))?;
    connect_as(pool, server, ADMIN_USER, admin_private).await
}

/// Connects to an already-provisioned `server` as `username` with `private_key`,
/// directly by key, or through the Cloudflare tunnel when the public SSH port has
/// been closed. Generalizes [`connect_admin`] to any provisioned identity; key
/// rotation uses it to verify a freshly deployed key authenticates as its user.
pub(crate) async fn connect_as(
    pool: &SqlitePool,
    server: &Server,
    username: &str,
    private_key: &str,
) -> Result<SshClient> {
    let auth = SshAuth::PrivateKey {
        pem: private_key.to_string(),
        passphrase: None,
    };

    match server.tunnel.as_ref().filter(|t| t.tunnel_id.is_some()) {
        Some(tunnel) => {
            let program = crate::infra::paths::cloudflared_binary_path()?;
            if !program.exists() {
                return Err(InfraError::Ssh(
                    "cloudflared binary not found; cannot reach the tunneled server".to_string(),
                )
                .into());
            }
            let args = [
                "access".to_string(),
                "ssh".to_string(),
                "--hostname".to_string(),
                tunnel.ssh_hostname(),
            ];
            known_hosts::connect_via_with_tofu(pool, &server.id, &program, &args, username, auth)
                .await
                .map_err(ServerError::from)
        }
        None => known_hosts::connect_with_tofu(
            pool,
            &server.id,
            SshConfig {
                host: server.ip.clone(),
                port: server.port.unwrap_or(22),
                username: username.to_string(),
                auth,
                expected_host_key: None,
            },
        )
        .await
        .map_err(ServerError::from),
    }
}

/// Resolves the connecting user's home directory, for building absolute paths to
/// uploaded secret files.
async fn resolve_home(ssh: &SshClient) -> Result<String> {
    let output = ssh.exec(&Script::from_code("echo \"$HOME\"")).await?;
    let home = output.stdout.trim();
    if output.success() && !home.is_empty() {
        Ok(home.to_string())
    } else {
        Err(InfraError::Ssh("could not resolve the admin home directory".to_string()).into())
    }
}

/// Reconnects as `admin`, re-uploads the bundle, ensures the Ansible runtime +
/// roles, and runs `playbooks` in order (sharing `extra_vars` and any
/// `secret_files`) within the single admin session.
///
/// `admin` has passwordless sudo, so no become-password file is needed. Secret
/// files are written 0600 once, their absolute paths injected into the variables,
/// and removed once the run finishes (whatever its outcome). When re-provisioning
/// a tunneled server, the port-closing playbook must come **last**: the
/// already-established admin session survives it (ESTABLISHED,RELATED + loopback),
/// like the first provisioning run.
pub async fn run_playbooks_as_admin<F>(
    pool: &SqlitePool,
    server: &Server,
    playbooks: &[&str],
    extra_vars: &BTreeMap<String, String>,
    secret_files: &[SecretFile],
    cancel: &CancellationToken,
    on_event: &mut F,
) -> Result<()>
where
    F: FnMut(ProvisioningEvent),
{
    if cancel.is_cancelled() {
        return Err(InfraError::Ssh("provisioning cancelled".into()).into());
    }
    on_event(ProvisioningEvent::Progress(
        "Connecting to the server as admin…".into(),
    ));
    let ssh = connect_admin(pool, server).await?;
    let home = resolve_home(&ssh).await?;
    let id = uuid::Uuid::new_v4().to_string();
    let root = format!("{home}/.fadogen/runs/{id}");
    let unit = format!("fadogen-admin-{id}.service");
    let result = async {
        // Uploads never share a mutable tree. The private parent protects even
        // newly-created SFTP files before their final mode is applied.
        let mut create = Script::new();
        create.var("RUN_ROOT", &root)?;
        create.line("umask 077; mkdir -p -- \"$RUN_ROOT\"");
        checked_exec(&ssh, &create).await?;
        transfer::upload_files(&ssh, &root, &assets::bundle()).await?;
        let staged = stage_run(&root, &id, playbooks, extra_vars, secret_files)?;
        for (target, contents) in &staged.private_files {
            ssh.upload(target, contents).await?;
            checked_exec(&ssh, &transfer::make_private(target)?).await?;
        }
        ssh.upload(&format!("{root}/run.sh"), &staged.script).await?;
        if cancel.is_cancelled() {
            return Err(InfraError::Ssh("provisioning cancelled".into()));
        }
        let service = service_script(&home, &root, &unit)?;
        let mut assembler = super::output::LineAssembler::new();
        let code = {
        let stream = ssh.exec_streaming(&service, |chunk| {
            let bytes = match chunk {
                crate::infra::ssh::SshChunk::Stdout(bytes) | crate::infra::ssh::SshChunk::Stderr(bytes) => bytes,
            };
            assembler.push(&bytes, |line| {
                if let Some(label) = super::output::task_label(line) {
                    on_event(ProvisioningEvent::Progress(label));
                }
                on_event(ProvisioningEvent::Log(line.to_string()));
            });
        });
        tokio::pin!(stream);
        tokio::select! {
            result = &mut stream => result?,
            () = cancel.cancelled() => {
                // The marker prevents a not-yet-registered service from starting
                // mutations. Once registered, stop waits for the whole cgroup,
                // including sudo descendants, before releasing its inherited lock.
                let stop = cancel_script(&root, &unit)?;
                let _ = tokio::time::timeout(std::time::Duration::from_secs(45), ssh.exec(&stop)).await;
                let _ = tokio::time::timeout(std::time::Duration::from_secs(45), &mut stream).await;
                return Err(InfraError::Ssh("provisioning cancelled; remote service stop requested".into()));
            }
        }
        };
        assembler.flush(|line| on_event(ProvisioningEvent::Log(line.to_string())));
        if code != 0 {
            return Err(InfraError::Ssh(assembler.failure_summary()
                .unwrap_or_else(|| format!("admin provisioning exited with code {code}"))));
        }
        Ok(())
    }.await;
    // ExecStopPost owns cleanup once a service has started. Only remove a
    // pre-service staging directory when systemd confirms the unit is absent;
    // an unknown SSH outcome must never race a still-running remote operation.
    if let Ok(cleanup) = cleanup_script(&root, &unit) {
        let _ = ssh.exec(&cleanup).await;
    }
    let _ = ssh.disconnect().await;
    result.map_err(ServerError::from)
}

/// What a run writes under its private directory `root`: the files set to
/// 0600, the secret files then the extra-vars that name them, and the script
/// the service runs. Only secret files carry secret values; the extra-vars
/// and the script carry their absolute paths.
pub(super) struct StagedRun {
    pub private_files: Vec<(String, Vec<u8>)>,
    pub script: Vec<u8>,
}

pub(super) fn stage_run(
    root: &str,
    id: &str,
    playbooks: &[&str],
    extra_vars: &BTreeMap<String, String>,
    secret_files: &[SecretFile],
) -> crate::infra::error::Result<StagedRun> {
    let mut private_files = Vec::new();
    let mut vars = extra_vars.clone();
    for secret in secret_files {
        let path = std::path::Path::new(&secret.relative_path);
        if path
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err(InfraError::Ssh(
                "secret file must stay inside the run directory".into(),
            ));
        }
        let target = format!("{root}/{}", secret.relative_path);
        private_files.push((target.clone(), secret.contents.as_bytes().to_vec()));
        vars.insert(secret.var_name.clone(), target);
    }
    let vars_file = format!("{root}/.fadogen-vars.json");
    let json = serde_json::to_vec(&vars).map_err(|e| InfraError::Ssh(e.to_string()))?;
    private_files.push((vars_file.clone(), json));
    let steps = [
        bootstrap::bootstrap_script(None)?,
        bootstrap::roles_script(root)?,
        runner::playbooks_script(root, playbooks, &[], None, Some(&vars_file), id)?,
    ];
    Ok(StagedRun {
        private_files,
        script: sequence_script(root, steps)?.render(),
    })
}

async fn checked_exec(ssh: &SshClient, script: &Script) -> crate::infra::error::Result<()> {
    let output = ssh.exec(script).await?;
    if output.success() {
        Ok(())
    } else {
        Err(InfraError::Ssh(format!(
            "remote staging failed (exit {})",
            output.exit_code
        )))
    }
}

/// Marks the run cancelled, which keeps a service not yet registered from
/// starting, then stops a registered one, which waits for its whole cgroup.
fn cancel_script(root: &str, unit: &str) -> crate::infra::error::Result<Script> {
    let mut script = Script::new();
    script.var("RUN_ROOT", root)?.var("UNIT", unit)?;
    script.line("touch -- \"$RUN_ROOT/cancelled\" && sudo -n systemctl stop -- \"$UNIT\"");
    Ok(script)
}

/// Removes the run's directory once systemd confirms its unit is absent.
fn cleanup_script(root: &str, unit: &str) -> crate::infra::error::Result<Script> {
    let mut script = Script::new();
    script.var("RUN_ROOT", root)?.var("UNIT", unit)?;
    script.line(
        "state=$(sudo -n systemctl show \"$UNIT\" -p LoadState --value) && \
         [ \"$state\" = not-found ] && rm -rf -- \"$RUN_ROOT\"",
    );
    Ok(script)
}

/// Runs `steps` in order, each in its own subshell, from a private umask,
/// unless the run was cancelled first.
///
/// flock's descriptor is inherited by the shell and all mutating descendants.
/// Failure in any step prevents later steps from running.
fn sequence_script(
    root: &str,
    steps: impl IntoIterator<Item = Script>,
) -> crate::infra::error::Result<Script> {
    let mut script = Script::new();
    script.var("ANSIBLE_ROOT", root)?;
    script.line("set -eu\numask 077\n[ ! -e \"$ANSIBLE_ROOT/cancelled\" ] || exit 125");
    for step in steps {
        script.line("(").append(step).line(")");
    }
    Ok(script)
}

fn systemd_word(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$")
    )
}

/// Runs the staged `run.sh` as a transient `admin` service holding the
/// provisioning lock, its output piped back over the session. The service's
/// own cleanup is a systemd property, a value written in systemd's syntax.
const SERVICE: &str = r#"sudo -n systemd-run --quiet --wait --pipe --collect \
  --service-type=exec --expand-environment=no --uid=admin \
  --property=KillMode=control-group --property=TimeoutStopSec=30s \
  --property=UMask=0077 \
  "--unit=$UNIT" "--setenv=HOME=$ADMIN_HOME" \
  --setenv=USER=admin --setenv=LOGNAME=admin \
  "--working-directory=$RUN_ROOT" "--property=$CLEANUP" \
  /usr/bin/flock -w 60 "$ADMIN_HOME/.fadogen/admin-provisioning.lock" \
  /bin/sh "$RUN_ROOT/run.sh""#;

pub(super) fn service_script(
    home: &str,
    root: &str,
    unit: &str,
) -> crate::infra::error::Result<Script> {
    let mut script = Script::new();
    script
        .var("UNIT", unit)?
        .var("ADMIN_HOME", home)?
        .var("RUN_ROOT", root)?
        .var(
            "CLEANUP",
            format!("ExecStopPost=/bin/rm -rf -- {}", systemd_word(root)),
        )?;
    script.line(SERVICE);
    Ok(script)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A step that touches `path`, given as a value.
    fn touch(path: &std::path::Path) -> Script {
        let mut script = Script::new();
        script.var("MARKER", path.to_str().unwrap()).unwrap();
        script.line("touch -- \"$MARKER\"");
        script
    }

    fn rendered(script: &Script) -> String {
        String::from_utf8(script.render()).unwrap()
    }

    #[test]
    fn sequence_stops_before_later_mutations_after_failure_or_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let marker = dir.path().join("mutated");
        let run = |steps: Vec<Script>| {
            std::process::Command::new("sh")
                .arg("-c")
                .arg(rendered(&sequence_script(root, steps).unwrap()))
                .status()
                .unwrap()
        };
        assert!(!run(vec![Script::from_code("false"), touch(&marker)]).success());
        assert!(!marker.exists());
        std::fs::write(dir.path().join("cancelled"), "").unwrap();
        assert!(!run(vec![touch(&marker)]).success());
        assert!(!marker.exists());
        std::fs::remove_file(dir.path().join("cancelled")).unwrap();
        assert!(run(vec![touch(&marker)]).success());
        assert!(marker.exists());
    }

    #[cfg(unix)]
    #[test]
    fn cancellation_marks_staging_even_when_unit_is_not_registered_yet() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let sudo = dir.path().join("sudo");
        crate::shared::test_exec::write_executable(&sudo, "#!/bin/sh\nexit 5\n", 0o700);
        let output = crate::infra::ssh::run_like_a_server(
            &cancel_script(root, "fadogen-admin-id.service").unwrap(),
            b"",
            |command| {
                command.env("PATH", format!("{root}:/usr/bin:/bin"));
            },
        );
        assert!(!output.status.success());
        assert!(dir.path().join("cancelled").exists());
        let status = std::process::Command::new("sh")
            .arg("-c")
            .arg(rendered(
                &sequence_script(root, [Script::from_code("exit 0")]).unwrap(),
            ))
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(125));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn remote_flock_survives_parent_exit_until_mutating_descendants_finish() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("lock");
        let release = dir.path().join("release");
        // The waiter reads the release path from its environment.
        let child = "timeout 10 sh -c 'while [ ! -e \"$RELEASE\" ]; do sleep 0.01; done' &";
        assert!(
            std::process::Command::new("flock")
                .arg(&lock)
                .args(["sh", "-c", child])
                .env("RELEASE", &release)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            !std::process::Command::new("flock")
                .args(["-w", "0.05"])
                .arg(&lock)
                .arg("true")
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(&release, "").unwrap();
        assert!(
            std::process::Command::new("flock")
                .args(["-w", "5"])
                .arg(&lock)
                .arg("true")
                .status()
                .unwrap()
                .success()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cancellation_while_waiting_for_remote_lock_prevents_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let lock = dir.path().join("lock");
        let acquired = dir.path().join("acquired");
        let release = dir.path().join("release");
        let mut holder = std::process::Command::new("flock")
            .arg(&lock)
            .args([
                "sh",
                "-c",
                "touch \"$ACQUIRED\"; timeout 10 sh -c 'while [ ! -e \"$RELEASE\" ]; do sleep 0.01; done'",
            ])
            .env("ACQUIRED", &acquired)
            .env("RELEASE", &release)
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !acquired.exists() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let marker = dir.path().join("mutated");
        let script = rendered(&sequence_script(root, [touch(&marker)]).unwrap());
        let mut waiting = std::process::Command::new("flock")
            .args(["-w", "5"])
            .arg(&lock)
            .args(["sh", "-c", &script])
            .spawn()
            .unwrap();
        std::fs::write(dir.path().join("cancelled"), "").unwrap();
        std::fs::write(&release, "").unwrap();
        assert_eq!(waiting.wait().unwrap().code(), Some(125));
        assert!(holder.wait().unwrap().success());
        assert!(!marker.exists());
    }

    /// The service holds one bounded lock for the whole admin cgroup, and
    /// every value reaches `systemd-run` as one word: a fake `sudo` prints
    /// the words it receives. Only the systemd property doubles its `$`,
    /// which systemd reads back once.
    #[cfg(unix)]
    #[test]
    fn service_holds_one_bounded_lock_for_the_entire_admin_cgroup() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().to_str().unwrap();
        crate::shared::test_exec::write_executable(
            &dir.path().join("sudo"),
            "#!/bin/sh\nfor a do printf '%s\\n' \"$a\"; done\n",
            0o700,
        );
        let home = "/home/it's $(id)";
        let root = "/home/it's $(id)/.fadogen/runs/id";
        let output = crate::infra::ssh::run_like_a_server(
            &service_script(home, root, "fadogen-admin-id.service").unwrap(),
            b"",
            |command| {
                command.env("PATH", format!("{bin}:/usr/bin:/bin"));
            },
        );
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).unwrap();
        let words: Vec<&str> = stdout.lines().collect();
        assert_eq!(
            words,
            [
                "-n",
                "systemd-run",
                "--quiet",
                "--wait",
                "--pipe",
                "--collect",
                "--service-type=exec",
                "--expand-environment=no",
                "--uid=admin",
                "--property=KillMode=control-group",
                "--property=TimeoutStopSec=30s",
                "--property=UMask=0077",
                "--unit=fadogen-admin-id.service",
                "--setenv=HOME=/home/it's $(id)",
                "--setenv=USER=admin",
                "--setenv=LOGNAME=admin",
                "--working-directory=/home/it's $(id)/.fadogen/runs/id",
                "--property=ExecStopPost=/bin/rm -rf -- \"/home/it's $$(id)/.fadogen/runs/id\"",
                "/usr/bin/flock",
                "-w",
                "60",
                "/home/it's $(id)/.fadogen/admin-provisioning.lock",
                "/bin/sh",
                "/home/it's $(id)/.fadogen/runs/id/run.sh",
            ]
        );
    }
}
