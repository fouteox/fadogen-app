//! Orchestrates an end-to-end provisioning run against a target server.

use std::collections::BTreeMap;
use std::time::Duration;

use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;

use super::known_hosts;
use super::model::ProvisioningEvent;
use super::runner::{self, PlaybookRun};
use super::{assets, bootstrap, transfer};
use crate::domain::dns01::provider::Dns01Provider;
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::servers::model::AddCustomServerParams;
use crate::domain::teams::model::{Server, ServerTunnel};
use crate::infra::error::InfraError;
use crate::infra::ssh::{SshAuth, SshClient, SshConfig};

/// Where the playbook bundle is uploaded on the target. Relative to the
/// connecting user's home, so creating it needs no elevated permissions.
pub(crate) const REMOTE_ROOT: &str = ".fadogen/ansible";

const PREPARE_SSH_PLAYBOOK: &str = "playbooks/prepare-ssh.yml";
const PROVISION_PLAYBOOK: &str = "playbooks/provision-server.yml";
const CLOUDFLARE_TUNNEL_PLAYBOOK: &str = "playbooks/cloudflare-tunnel.yml";

/// Pinned tag of the `cloudflare/cloudflared` connector image deployed as a
/// rootless Unit on tunneled servers (ADR 0005): never `latest`, no AutoUpdate,
/// no replica. Proven end to end by spike #15. Updating the fleet is a
/// deliberate act: bump this constant, ship the app, re-provision, each switch
/// costs ~90-96 s of tunnel SSH outage, and an unpullable tag leaves the Unit
/// retrying with the access down, so rolling back means reverting this tag and
/// re-provisioning again.
const CLOUDFLARED_IMAGE_TAG: &str = "2026.8.2";

/// 0600 file (relative to `REMOTE_ROOT`) holding the sudo password for Ansible.
const BECOME_FILE: &str = ".become-pass";

/// The dedicated non-root user the app always creates and manages. Not
/// configurable, every provisioned server is managed through `deploy`, whose
/// only capabilities are rootless Podman and its own systemd user instance.
pub const MANAGED_USER: &str = "deploy";

/// The dedicated privileged automation user (key-only, passwordless sudo, never
/// root) created on every server. Used for privileged operations the
/// unprivileged `deploy` user cannot perform, closing the SSH port behind a
/// tunnel, and re-provisioning.
pub const ADMIN_USER: &str = "admin";

/// Keep retrying the initial connection for this long: a freshly created VPS
/// often assigns its IP before sshd starts accepting connections.
const INITIAL_CONNECT_DEADLINE: Duration = Duration::from_secs(180);

/// Keep retrying the tunnel verification for this long: a freshly created CNAME
/// and connector take a moment to register at Cloudflare's edge, and after a
/// deferred connector restart (re-provisioning with a new image tag) the access
/// is down for the measured ~90-96 s of edge re-registration, pull included.
const TUNNEL_VERIFY_DEADLINE: Duration = Duration::from_secs(180);

/// Delay between connection/verification attempts.
const CONNECT_RETRY_DELAY: Duration = Duration::from_secs(5);

/// How long a tunneled re-provisioning waits before verifying the tunnel. The
/// connector role's deferred restart fires ~15 s after its play (the transient
/// unit's grace sleep in `roles/cloudflared/tasks/main.yml`, keep this well
/// above it): holding verification past that window guarantees a success can
/// only come from the connector carrying the new configuration, never from the
/// old one answering just before the swap.
const DEFERRED_RESTART_SETTLE: Duration = Duration::from_secs(30);

/// Provisions `server` end-to-end and returns the managed username future
/// operations should connect as (always [`MANAGED_USER`]).
///
/// Connect with the server's **initial** credentials (the first connection),
/// install the Ansible runtime + Galaxy roles, then **always** create the
/// dedicated `deploy` user and deploy the server's managed public key. User
/// creation runs via `sudo`, a no-op when connected as root, and using the
/// sudo password (or passwordless sudo) otherwise.
///
/// The managed user is verified reachable by the managed key *before* hardening
/// disables root/password login, so a broken deployment aborts safely. Finally
/// the hardening playbook runs.
///
/// `on_event` keeps this domain code free of any Tauri dependency; the command
/// layer adapts it to the app's event emitter.
pub async fn provision<F>(
    pool: &SqlitePool,
    server: Server,
    cancel: CancellationToken,
    mut on_event: F,
) -> Result<String>
where
    F: FnMut(ProvisioningEvent),
{
    // The managed (deploy) and admin keypairs are generated when the server is
    // added; they are what all connections after provisioning use.
    let managed_public = server
        .managed_public_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no managed public key".to_string()))?;
    let managed_private = server
        .managed_private_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no managed private key".to_string()))?;
    let admin_public = server
        .admin_public_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no admin public key".to_string()))?;
    let admin_private = server
        .admin_private_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no admin private key".to_string()))?;

    // A materialized tunnel (token present) means we provision zero-trust SSH:
    // install the connector, then close the public SSH port.
    let tunnel = server
        .tunnel
        .as_ref()
        .filter(|t| t.tunnel_token.is_some() && t.tunnel_id.is_some());

    let ssh = connect_initial_with_retry(pool, &server, &cancel, &mut on_event).await?;

    // Upload the bundle first so the sudo-password file can live under it.
    on_event(ProvisioningEvent::Progress(
        "Uploading playbooks to the server…".to_string(),
    ));
    transfer::upload_files(&ssh, REMOTE_ROOT, &assets::bundle()).await?;

    // Provide the sudo password (if any) via a 0600 file so it never appears in
    // argv, used both by the `apt` step in bootstrap and by the playbooks.
    // `None` means root or passwordless sudo.
    let become_file = match server.sudo_password.as_deref() {
        Some(password) => {
            write_become_file(&ssh, password).await?;
            Some(BECOME_FILE)
        }
        None => None,
    };

    // Bootstrap runs from the home directory, so it needs the path relative to
    // home; the playbooks run from REMOTE_ROOT and use BECOME_FILE directly.
    let bootstrap_become = become_file.map(|_| format!("{REMOTE_ROOT}/{BECOME_FILE}"));

    let vars = provisioning_vars(managed_public, admin_public, tunnel);

    let prepare = PlaybookRun {
        remote_root: REMOTE_ROOT,
        playbook: PREPARE_SSH_PLAYBOOK,
        extra_vars: &vars,
        tags: &[],
        become_password_file: become_file,
    };
    let tunnel_install = PlaybookRun {
        remote_root: REMOTE_ROOT,
        playbook: CLOUDFLARE_TUNNEL_PLAYBOOK,
        extra_vars: &vars,
        tags: &[],
        become_password_file: become_file,
    };
    let provision = PlaybookRun {
        remote_root: REMOTE_ROOT,
        playbook: PROVISION_PLAYBOOK,
        extra_vars: &vars,
        tags: &[],
        become_password_file: become_file,
    };

    // Drive the first run from an explicit, ordered plan. The ordering is
    // safety-critical, every reachability check must run *before* hardening
    // disables root/password login and (with a tunnel) closes the public SSH
    // port, so it lives in [`first_run_steps`] and is unit-tested in isolation.
    // The loop short-circuits on the first error, so a failed check aborts before
    // `Harden` ever runs, leaving the server reachable for a retry. The `?`s
    // return from this block (not the function), so the sudo-password file is
    // always cleaned up below regardless of where a step fails.
    let result = async {
        on_event(ProvisioningEvent::Progress(
            "Installing the Ansible runtime on the server…".to_string(),
        ));
        bootstrap::ensure_ansible(&ssh, bootstrap_become.as_deref()).await?;
        on_event(ProvisioningEvent::Progress(
            "Installing Ansible roles and collections…".to_string(),
        ));
        bootstrap::ensure_roles(&ssh, REMOTE_ROOT).await?;

        let tunnel_hostname = tunnel.map(ServerTunnel::ssh_hostname);
        for step in first_run_steps(tunnel.is_some()) {
            match step {
                FirstRunStep::RunPrepare => {
                    // Create the deploy + admin users and deploy their keys.
                    runner::run_playbook(&ssh, &prepare, &cancel, &mut on_event).await?;
                }
                FirstRunStep::ValidateDeploy => {
                    on_event(ProvisioningEvent::Progress(
                        "Verifying the deploy and admin users are reachable…".to_string(),
                    ));
                    validate_user(pool, &server, MANAGED_USER, managed_private).await?;
                }
                FirstRunStep::ValidateAdmin => {
                    validate_user(pool, &server, ADMIN_USER, admin_private).await?;
                }
                FirstRunStep::InstallTunnelConnector => {
                    // Install the cloudflared connector (token-based) on the target.
                    on_event(ProvisioningEvent::Progress(
                        "Installing the Cloudflare tunnel connector…".to_string(),
                    ));
                    runner::run_playbook(&ssh, &tunnel_install, &cancel, &mut on_event).await?;
                }
                FirstRunStep::VerifyTunnel => {
                    // Confirm privileged access still works THROUGH the tunnel before
                    // the firewall closes the public SSH port (otherwise a broken
                    // tunnel would lock the server out of all remote management).
                    on_event(ProvisioningEvent::Progress(
                        "Verifying the Cloudflare tunnel (admin access)…".to_string(),
                    ));
                    if let Some(hostname) = &tunnel_hostname {
                        verify_admin_via_tunnel(pool, &server.id, hostname, admin_private, &cancel)
                            .await?;
                    }
                }
                FirstRunStep::Harden => {
                    // Harden the server; with a tunnel, this also closes the public
                    // SSH port (the established session survives, ESTABLISHED,RELATED
                    // is accepted).
                    runner::run_playbook(&ssh, &provision, &cancel, &mut on_event).await?;
                }
            }
        }
        Ok::<(), ServerError>(())
    }
    .await;

    if become_file.is_some() {
        let _ = ssh
            .exec(&format!(
                "rm -f {}",
                super::shell_quote(&format!("{REMOTE_ROOT}/{BECOME_FILE}"))
            ))
            .await;
    }
    let _ = ssh.disconnect().await;
    result.map(|()| MANAGED_USER.to_string())
}

/// A step in the first-run provisioning sequence, ordered so hardening, which
/// disables root/password login and, with a tunnel, closes the public SSH port,
/// only runs after every reachability check has passed. Extracted as data so this
/// safety-critical ordering is unit-testable without any network I/O.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstRunStep {
    /// Create the `deploy` + `admin` users and deploy their keys.
    RunPrepare,
    /// Confirm the `deploy` user is reachable by its managed key.
    ValidateDeploy,
    /// Confirm the `admin` user is reachable by its key.
    ValidateAdmin,
    /// Install the cloudflared connector (tunnel only).
    InstallTunnelConnector,
    /// Confirm admin access works through the tunnel (tunnel only).
    VerifyTunnel,
    /// Harden the host; with a tunnel this also closes the public SSH port.
    Harden,
}

/// Builds the ordered first-run step sequence. `Harden` is always last, after
/// both reachability checks and, with a tunnel, after the connector is installed
/// and verified, so a broken key or tunnel aborts the run before access is ever
/// restricted, never locking the server out.
fn first_run_steps(has_tunnel: bool) -> Vec<FirstRunStep> {
    let mut steps = vec![
        FirstRunStep::RunPrepare,
        FirstRunStep::ValidateDeploy,
        FirstRunStep::ValidateAdmin,
    ];
    if has_tunnel {
        steps.push(FirstRunStep::InstallTunnelConnector);
        steps.push(FirstRunStep::VerifyTunnel);
    }
    steps.push(FirstRunStep::Harden);
    steps
}

/// Builds the Ansible extra-vars shared by the provisioning playbooks (managed +
/// admin users/keys, `ansible_user`, tunnel state). Used by both the first-run
/// [`provision`] and [`reprovision`].
fn provisioning_vars(
    managed_public: &str,
    admin_public: &str,
    tunnel: Option<&ServerTunnel>,
) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::new();
    vars.insert("fadogen_target_user".to_string(), MANAGED_USER.to_string());
    vars.insert(
        "fadogen_ssh_public_key".to_string(),
        managed_public.to_string(),
    );
    vars.insert("fadogen_admin_user".to_string(), ADMIN_USER.to_string());
    vars.insert(
        "fadogen_admin_public_key".to_string(),
        admin_public.to_string(),
    );
    vars.insert(
        "has_cloudflare_tunnel".to_string(),
        tunnel.is_some().to_string(),
    );
    // Tunnel connector variables (consumed by cloudflare-tunnel.yml; ignored by
    // the other playbooks). Present only when zero-trust SSH is provisioned.
    if let Some(t) = tunnel {
        vars.insert(
            "tunnel_id".to_string(),
            t.tunnel_id.clone().unwrap_or_default(),
        );
        vars.insert(
            "tunnel_token".to_string(),
            t.tunnel_token.clone().unwrap_or_default(),
        );
        vars.insert("ssh_hostname".to_string(), t.ssh_hostname());
        vars.insert(
            "cloudflared_image_tag".to_string(),
            CLOUDFLARED_IMAGE_TAG.to_string(),
        );
    }
    vars
}

/// Re-runs the provisioning playbooks against an already-provisioned `server`,
/// connecting as the privileged `admin` identity (directly, or through the
/// Cloudflare tunnel when the public port is closed) instead of the initial
/// credentials, which `mark_provisioned` wiped once hardening disabled root and
/// password auth. Re-deploys the deploy/admin users and keys, re-applies
/// hardening, the nftables firewall and the rootless Podman setup, and
/// reconciles the tunnel connector Unit (if any). Every playbook is idempotent.
///
/// On a tunneled server the run rides through the connector it manages, so the
/// connector playbook runs in deferred mode: a needed restart (an image-tag
/// update) is scheduled as a detached transient unit after the run, and the
/// tunnel is then re-verified out-of-band, through the ~90 s edge re-registration
/// the spike measured, before this returns.
pub async fn reprovision<F>(
    pool: &SqlitePool,
    server: Server,
    acme_email: Option<String>,
    cancel: CancellationToken,
    mut on_event: F,
) -> Result<()>
where
    F: FnMut(ProvisioningEvent),
{
    let managed_public = server
        .managed_public_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no managed public key".to_string()))?;
    let admin_public = server
        .admin_public_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no admin public key".to_string()))?;

    let tunnel = server
        .tunnel
        .as_ref()
        .filter(|t| t.tunnel_token.is_some() && t.tunnel_id.is_some());

    require_acme_for_existing_dns(&server.dns_providers, acme_email.as_deref())?;

    let mut vars = provisioning_vars(managed_public, admin_public, tunnel);
    if tunnel.is_some() {
        // The run reaches the server through the very connector the playbook
        // manages: an in-play restart would sever the session mid-run, so a
        // needed restart (image-tag update) is deferred to a detached transient
        // unit fired as the run's final act.
        vars.insert(
            "cloudflared_deferred_restart".to_string(),
            "true".to_string(),
        );
    }

    let playbooks = reprovision_playbooks(tunnel.is_some());

    super::post_provision::run_playbooks_as_admin(
        pool,
        &server,
        &playbooks,
        &vars,
        &[],
        &cancel,
        &mut on_event,
    )
    .await?;

    // A deferred restart may be about to replace the connector; prove the tunnel
    // serves before declaring the re-provisioning done. Verification only starts
    // once the deferred-restart window has passed, so a success can never be the
    // old connector answering just before the swap kills it, after the window,
    // whatever answers carries the new configuration. The verify deadline then
    // absorbs the measured ~90-96 s edge re-registration.
    if let Some(t) = tunnel {
        let admin_private = server.admin_private_key.as_deref().ok_or_else(|| {
            ServerError::Validation("server has no admin private key".to_string())
        })?;
        on_event(ProvisioningEvent::Progress(
            "Verifying the Cloudflare tunnel (admin access)…".to_string(),
        ));
        tokio::select! {
            () = cancel.cancelled() => {
                return Err(InfraError::Ssh(
                    "re-provisioning cancelled while waiting for the connector".to_string(),
                )
                .into());
            }
            () = tokio::time::sleep(DEFERRED_RESTART_SETTLE) => {}
        }
        verify_admin_via_tunnel(pool, &server.id, &t.ssh_hostname(), admin_private, &cancel)
            .await?;
    }
    Ok(())
}

/// Ordered playbooks for re-provisioning. On a tunneled server the connector
/// playbook is always **last**: it may schedule a detached connector restart
/// (deferred mode) that severs the tunnel the whole run rides on, so nothing may
/// run after it. `PROVISION_PLAYBOOK`, which re-closes the public SSH port,
/// still executes under the established admin session, which survives it
/// (ESTABLISHED,RELATED), exactly as on the first run. Extracted so the ordering
/// is unit-testable.
fn reprovision_playbooks(has_tunnel: bool) -> Vec<&'static str> {
    let mut playbooks = vec![PREPARE_SSH_PLAYBOOK, PROVISION_PLAYBOOK];
    if has_tunnel {
        playbooks.push(CLOUDFLARE_TUNNEL_PLAYBOOK);
    }
    playbooks
}

/// Guards re-provisioning: a server carrying a DNS-01 provider keeps needing
/// ACME, so it must have the global ACME email set. A server with no DNS
/// provider needs no email.
fn require_acme_for_existing_dns(
    dns_providers: &[Dns01Provider],
    acme_email: Option<&str>,
) -> Result<()> {
    if dns_providers.is_empty() {
        return Ok(());
    }
    require_acme_email(acme_email)
}

/// Refuses without the global ACME email, which every DNS-01 challenge needs:
/// shared by the deposit of a DNS-01 token and the re-provisioning of a server
/// that carries one.
pub(crate) fn require_acme_email(acme_email: Option<&str>) -> Result<()> {
    if acme_email.is_none_or(str::is_empty) {
        return Err(ServerError::Validation(
            "a DNS-01 provider needs the ACME email to be set".to_string(),
        ));
    }
    Ok(())
}

/// Opens the initial connection, retrying while the host refuses or times out:
/// a freshly created VPS commonly assigns its IP before sshd accepts
/// connections. Honors `cancel` so the wait can be aborted, and reports
/// progress so the UI isn't frozen while waiting.
async fn connect_initial_with_retry<F>(
    pool: &SqlitePool,
    server: &Server,
    cancel: &CancellationToken,
    on_event: &mut F,
) -> Result<SshClient>
where
    F: FnMut(ProvisioningEvent),
{
    on_event(ProvisioningEvent::Progress(
        "Connecting to the server over SSH…".to_string(),
    ));

    let deadline = tokio::time::Instant::now() + INITIAL_CONNECT_DEADLINE;
    let mut attempt: u32 = 0;
    loop {
        attempt += 1;
        match known_hosts::connect_with_tofu(pool, &server.id, initial_config(server)?).await {
            Ok(ssh) => return Ok(ssh),
            Err(e) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(e.into());
                }
                on_event(ProvisioningEvent::Progress(format!(
                    "Server not ready yet, retrying SSH connection (attempt {attempt})…"
                )));
                tokio::select! {
                    () = cancel.cancelled() => {
                        return Err(InfraError::Ssh(
                            "provisioning cancelled while waiting for the server".to_string(),
                        )
                        .into());
                    }
                    () = tokio::time::sleep(CONNECT_RETRY_DELAY) => {}
                }
            }
        }
    }
}

/// Writes `password` to the 0600 become-password file over SFTP (no argv
/// exposure), so Ansible can read it via `--become-password-file`.
async fn write_become_file(ssh: &SshClient, password: &str) -> Result<()> {
    let path = format!("{REMOTE_ROOT}/{BECOME_FILE}");
    ssh.upload(&path, password.as_bytes()).await?;
    let output = ssh
        .exec(&format!("chmod 600 {}", super::shell_quote(&path)))
        .await?;
    if output.success() {
        Ok(())
    } else {
        Err(InfraError::Ssh(format!(
            "failed to secure become-password file (exit {}): {}",
            output.exit_code,
            output.stderr.trim()
        ))
        .into())
    }
}

/// Opens a short-lived direct connection as `user` with the deployed key and
/// confirms it lands on that user, validating the key deployment.
async fn validate_user(
    pool: &SqlitePool,
    server: &Server,
    user: &str,
    private_key: &str,
) -> Result<()> {
    let config = SshConfig {
        host: server.ip.clone(),
        port: server.port.unwrap_or(22),
        username: user.to_string(),
        auth: SshAuth::PrivateKey {
            pem: private_key.to_string(),
            passphrase: None,
        },
        expected_host_key: None,
    };
    let ssh = known_hosts::connect_with_tofu(pool, &server.id, config)
        .await
        .map_err(|e| InfraError::Ssh(format!("user '{user}' not reachable by key: {e}")))?;
    let output = ssh.exec("id -un").await?;
    let _ = ssh.disconnect().await;

    if output.success() && output.stdout.trim() == user {
        Ok(())
    } else {
        Err(InfraError::Ssh(format!(
            "user validation failed (expected '{user}', got '{}')",
            output.stdout.trim()
        ))
        .into())
    }
}

/// Confirms privileged access works through the Cloudflare tunnel: connects as
/// `admin` over `cloudflared access ssh --hostname <ssh_hostname>` and checks it
/// lands on `admin`. Retried until [`TUNNEL_VERIFY_DEADLINE`] since a freshly
/// created CNAME + connector takes a moment to register at Cloudflare's edge.
/// Run *before* the firewall closes the public SSH port, so a broken tunnel
/// aborts safely instead of locking the server out of all remote management.
pub(crate) async fn verify_admin_via_tunnel(
    pool: &SqlitePool,
    server_id: &str,
    ssh_hostname: &str,
    admin_private: &str,
    cancel: &CancellationToken,
) -> Result<()> {
    let program = crate::infra::paths::cloudflared_binary_path()?;
    if !program.exists() {
        return Err(InfraError::Ssh(
            "cloudflared binary not found; cannot verify the tunnel".to_string(),
        )
        .into());
    }
    let args = [
        "access".to_string(),
        "ssh".to_string(),
        "--hostname".to_string(),
        ssh_hostname.to_string(),
    ];

    let deadline = tokio::time::Instant::now() + TUNNEL_VERIFY_DEADLINE;
    loop {
        let auth = SshAuth::PrivateKey {
            pem: admin_private.to_string(),
            passphrase: None,
        };
        let attempt_error = match known_hosts::connect_via_with_tofu(
            pool, server_id, &program, &args, ADMIN_USER, auth,
        )
        .await
        {
            Ok(ssh) => {
                let output = ssh.exec("id -un").await;
                let _ = ssh.disconnect().await;
                match output {
                    Ok(o) if o.success() && o.stdout.trim() == ADMIN_USER => return Ok(()),
                    Ok(o) => format!("unexpected tunnel user '{}'", o.stdout.trim()),
                    Err(e) => e.to_string(),
                }
            }
            Err(e) => e.to_string(),
        };

        if tokio::time::Instant::now() >= deadline {
            return Err(InfraError::Ssh(format!(
                "Cloudflare tunnel verification failed: {attempt_error}"
            ))
            .into());
        }
        tokio::select! {
            () = cancel.cancelled() => {
                return Err(InfraError::Ssh(
                    "provisioning cancelled while verifying the tunnel".to_string(),
                )
                .into());
            }
            () = tokio::time::sleep(CONNECT_RETRY_DELAY) => {}
        }
    }
}

/// Builds the SSH config for the **initial** (first) connection from the
/// server's initial credentials.
fn initial_config(server: &Server) -> Result<SshConfig> {
    Ok(SshConfig {
        host: server.ip.clone(),
        port: server.port.unwrap_or(22),
        username: server
            .username
            .clone()
            .unwrap_or_else(|| "root".to_string()),
        auth: select_auth(
            server.initial_agent_public_key.as_deref(),
            server.initial_private_key.as_deref(),
            server.password.as_deref(),
        )?,
        expected_host_key: None,
    })
}

/// Picks an initial authentication method: an SSH-agent identity (manual
/// servers) first, then a stored private key (cloud bootstrap), then a password.
fn select_auth(
    agent_public_key: Option<&str>,
    private_key: Option<&str>,
    password: Option<&str>,
) -> Result<SshAuth> {
    match (agent_public_key, private_key, password) {
        (Some(public_key), _, _) => Ok(SshAuth::Agent {
            public_key: public_key.to_string(),
        }),
        (None, Some(pem), _) => Ok(SshAuth::PrivateKey {
            pem: pem.to_string(),
            passphrase: None,
        }),
        (None, None, Some(pw)) => Ok(SshAuth::Password(pw.to_string())),
        (None, None, None) => Err(ServerError::Validation(
            "no SSH credentials available for server".to_string(),
        )),
    }
}

/// Validates that a custom server is usable **before** it is persisted:
/// reachable over SSH, the initial credentials authenticate, and root access is
/// available. Mirrors the legacy app's connection test at add time so a server
/// with bad credentials never lands in the UI.
pub async fn verify_custom_server(params: &AddCustomServerParams) -> Result<()> {
    let auth = match (&params.agent_public_key, &params.password) {
        (Some(public_key), _) => SshAuth::Agent {
            public_key: public_key.clone(),
        },
        (None, Some(password)) => SshAuth::Password(password.clone()),
        (None, None) => {
            return Err(ServerError::Validation(
                "no SSH credentials provided (select an agent key or a password)".to_string(),
            ));
        }
    };

    let config = SshConfig {
        host: params.ip.clone(),
        port: params.port.unwrap_or(22),
        username: params
            .username
            .clone()
            .unwrap_or_else(|| "root".to_string()),
        auth,
        expected_host_key: None,
    };

    let ssh = SshClient::connect(config).await?;
    let result = verify_root_access(&ssh, params.sudo_password.as_deref()).await;
    let _ = ssh.disconnect().await;
    result
}

/// Confirms root is reachable: directly, via passwordless sudo, or via the
/// supplied sudo password (fed through a 0600 file, never argv).
async fn verify_root_access(ssh: &SshClient, sudo_password: Option<&str>) -> Result<()> {
    if ssh.exec("id -un").await?.stdout.trim() == "root" {
        return Ok(());
    }

    let passwordless = ssh.exec("sudo -n id -un").await?;
    if passwordless.success() && passwordless.stdout.trim() == "root" {
        return Ok(());
    }

    let Some(password) = sudo_password else {
        return Err(ServerError::Validation(
            "sudo requires a password: provide a sudo password or enable passwordless sudo"
                .to_string(),
        ));
    };

    // Feed the password to `sudo -S` via a 0600 file so it never appears in argv.
    const CHECK_FILE: &str = ".fadogen-sudo-check";
    ssh.upload(CHECK_FILE, format!("{password}\n").as_bytes())
        .await?;
    let _ = ssh
        .exec(&format!("chmod 600 {}", super::shell_quote(CHECK_FILE)))
        .await;
    let output = ssh
        .exec(&format!(
            "sudo -S -k id -un < {}",
            super::shell_quote(CHECK_FILE)
        ))
        .await;
    let _ = ssh
        .exec(&format!("rm -f {}", super::shell_quote(CHECK_FILE)))
        .await;

    if output?.stdout.trim() == "root" {
        Ok(())
    } else {
        Err(InfraError::Ssh("sudo password was rejected".to_string()).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_auth_prefers_agent() {
        let auth = select_auth(Some("ssh-ed25519 AAAA"), Some("KEY"), Some("pw")).unwrap();
        assert!(matches!(auth, SshAuth::Agent { public_key } if public_key == "ssh-ed25519 AAAA"));
    }

    #[tokio::test]
    async fn verify_custom_server_errors_without_credentials() {
        let params = AddCustomServerParams {
            name: "x".to_string(),
            ip: "203.0.113.1".to_string(),
            username: None,
            port: None,
            password: None,
            sudo_password: None,
            agent_public_key: None,
            tunnel: None,
        };
        // No agent key and no password → rejected before any network access.
        assert!(verify_custom_server(&params).await.is_err());
    }

    #[test]
    fn select_auth_uses_private_key_over_password() {
        let auth = select_auth(None, Some("KEY"), Some("pw")).unwrap();
        assert!(matches!(auth, SshAuth::PrivateKey { pem, .. } if pem == "KEY"));
    }

    #[test]
    fn select_auth_falls_back_to_password() {
        let auth = select_auth(None, None, Some("pw")).unwrap();
        assert!(matches!(auth, SshAuth::Password(pw) if pw == "pw"));
    }

    #[test]
    fn select_auth_errors_without_credentials() {
        assert!(select_auth(None, None, None).is_err());
    }

    fn sample_tunnel() -> ServerTunnel {
        ServerTunnel {
            integration_id: "int-1".to_string(),
            zone_id: "zone-1".to_string(),
            zone_name: "example.com".to_string(),
            ssh_subdomain: "ssh".to_string(),
            tunnel_id: Some("tid".to_string()),
            tunnel_token: Some("ttok".to_string()),
            dns_record_id: Some("rec".to_string()),
            previous_tunnel_id: None,
            previous_tunnel_token: None,
        }
    }

    #[test]
    fn first_run_steps_without_tunnel_validate_users_then_harden() {
        assert_eq!(
            first_run_steps(false),
            vec![
                FirstRunStep::RunPrepare,
                FirstRunStep::ValidateDeploy,
                FirstRunStep::ValidateAdmin,
                FirstRunStep::Harden,
            ]
        );
    }

    #[test]
    fn first_run_steps_with_tunnel_insert_install_and_verify_before_harden() {
        assert_eq!(
            first_run_steps(true),
            vec![
                FirstRunStep::RunPrepare,
                FirstRunStep::ValidateDeploy,
                FirstRunStep::ValidateAdmin,
                FirstRunStep::InstallTunnelConnector,
                FirstRunStep::VerifyTunnel,
                FirstRunStep::Harden,
            ]
        );
    }

    #[test]
    fn first_run_hardening_is_always_last_so_a_failed_check_never_locks_out() {
        // Safety invariant: hardening disables root/password login and (with a
        // tunnel) closes the public SSH port. The provisioning loop runs these
        // steps in order and short-circuits on the first error, so every check
        // sitting *before* `Harden` is a gate, if it fails, `Harden` is never
        // reached and the server stays reachable for a retry. Asserting the plan
        // ordering therefore asserts the anti-lockout guarantee for both shapes.
        let position = |steps: &[FirstRunStep], target: FirstRunStep| {
            steps
                .iter()
                .position(|s| *s == target)
                .expect("step present")
        };

        for has_tunnel in [false, true] {
            let steps = first_run_steps(has_tunnel);
            let harden = position(&steps, FirstRunStep::Harden);
            assert_eq!(harden, steps.len() - 1, "Harden must be the final step");

            assert!(
                position(&steps, FirstRunStep::ValidateDeploy) < harden,
                "deploy reachability is verified before hardening"
            );
            assert!(
                position(&steps, FirstRunStep::ValidateAdmin) < harden,
                "admin reachability is verified before hardening"
            );

            if has_tunnel {
                let install = position(&steps, FirstRunStep::InstallTunnelConnector);
                let verify = position(&steps, FirstRunStep::VerifyTunnel);
                assert!(
                    install < verify,
                    "connector is installed before it is verified"
                );
                assert!(
                    verify < harden,
                    "the tunnel is proven before the public SSH port is closed"
                );
            } else {
                assert!(!steps.contains(&FirstRunStep::InstallTunnelConnector));
                assert!(!steps.contains(&FirstRunStep::VerifyTunnel));
            }
        }
    }

    #[test]
    fn reprovision_runs_the_connector_playbook_last_on_tunneled_servers() {
        assert_eq!(
            reprovision_playbooks(false),
            vec![PREPARE_SSH_PLAYBOOK, PROVISION_PLAYBOOK]
        );
        let with_tunnel = reprovision_playbooks(true);
        assert_eq!(
            with_tunnel,
            vec![
                PREPARE_SSH_PLAYBOOK,
                PROVISION_PLAYBOOK,
                CLOUDFLARE_TUNNEL_PLAYBOOK,
            ]
        );
        // A tunneled re-provisioning rides through the connector it manages: an
        // image-tag update is applied by a detached restart that severs that very
        // session, so the connector playbook must be the last thing the run does,
        // any playbook after it would be killed mid-run. The port-closing
        // PROVISION_PLAYBOOK still runs under the established session (which
        // survives it via ESTABLISHED,RELATED), as on the first run.
        assert_eq!(*with_tunnel.last().unwrap(), CLOUDFLARE_TUNNEL_PLAYBOOK);
    }

    #[test]
    fn cloudflared_image_tag_is_pinned() {
        // The connector image is pinned by tag, never floating (ADR 0005): no
        // `latest`, no AutoUpdate. Updates ship as a deliberate bump of this
        // constant applied at re-provisioning.
        assert!(!CLOUDFLARED_IMAGE_TAG.is_empty());
        assert_ne!(CLOUDFLARED_IMAGE_TAG, "latest");
        assert!(
            CLOUDFLARED_IMAGE_TAG
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.'),
            "tag must be a release version, not a channel name"
        );
    }

    #[test]
    fn require_acme_for_existing_dns_demands_email_only_when_providers_exist() {
        // No DNS providers → an ACME email is not required (Ok even absent/empty).
        assert!(require_acme_for_existing_dns(&[], None).is_ok());
        assert!(require_acme_for_existing_dns(&[], Some("")).is_ok());

        // DNS providers configured → a (non-empty) email is mandatory.
        let providers = vec![Dns01Provider::Cloudflare];
        assert!(require_acme_for_existing_dns(&providers, Some("ops@example.com")).is_ok());
        assert!(require_acme_for_existing_dns(&providers, None).is_err());
        assert!(require_acme_for_existing_dns(&providers, Some("")).is_err());
    }

    #[test]
    fn provisioning_vars_sets_users_and_keys_with_no_tunnel_by_default() {
        let vars = provisioning_vars("MANAGED_PUB", "ADMIN_PUB", None);
        assert_eq!(vars.get("fadogen_target_user").unwrap(), MANAGED_USER);
        assert_eq!(vars.get("fadogen_admin_user").unwrap(), ADMIN_USER);
        assert_eq!(vars.get("fadogen_ssh_public_key").unwrap(), "MANAGED_PUB");
        assert_eq!(vars.get("fadogen_admin_public_key").unwrap(), "ADMIN_PUB");
        assert_eq!(vars.get("has_cloudflare_tunnel").unwrap(), "false");
        // No tunnel → no connector variables. The Docker-era variables must
        // never come back: no playbook consumes them anymore.
        for absent in [
            "tunnel_id",
            "tunnel_token",
            "ssh_hostname",
            "cloudflared_image_tag",
            "dns_providers",
            "acme_email",
            "is_reprovision",
            "ansible_user",
        ] {
            assert!(!vars.contains_key(absent), "{absent} must be absent");
        }
    }

    #[test]
    fn provisioning_vars_exposes_connector_variables_when_tunnel_present() {
        let tunnel = sample_tunnel();
        let vars = provisioning_vars("MP", "AP", Some(&tunnel));
        assert_eq!(vars.get("has_cloudflare_tunnel").unwrap(), "true");
        assert_eq!(vars.get("tunnel_id").unwrap(), "tid");
        assert_eq!(vars.get("tunnel_token").unwrap(), "ttok");
        assert_eq!(vars.get("ssh_hostname").unwrap(), "ssh.example.com");
        // The app pilots the connector image: the pinned tag is handed to the
        // cloudflared role, which templates it into the Quadlet Unit.
        assert_eq!(
            vars.get("cloudflared_image_tag").unwrap(),
            CLOUDFLARED_IMAGE_TAG
        );
        // The synchronous start path is the default: the deferred-restart flag is
        // a re-provisioning concern, added by `reprovision` alone.
        assert!(!vars.contains_key("cloudflared_deferred_restart"));
    }
}
