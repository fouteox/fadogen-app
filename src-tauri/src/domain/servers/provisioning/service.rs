//! Orchestrates an end-to-end provisioning run against a target server.

use std::collections::BTreeMap;
use std::time::Duration;

use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;

use super::known_hosts;
use super::model::ProvisioningEvent;
use super::runner::{self, PlaybookRun};
use super::{assets, bootstrap, transfer};
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::servers::model::AddCustomServerParams;
use crate::domain::teams::model::{HostAccess, Server, ServerTunnel};
use crate::infra::error::InfraError;
use crate::infra::ssh::{SshAuth, SshClient, SshConfig};
use crate::shared::shell::Script;

mod connection;
mod plan;
#[cfg(test)]
mod tests;

pub(super) use connection::connect_initial;
#[cfg(test)]
use connection::select_auth;
pub(crate) use connection::verify_admin_via_tunnel;
pub use connection::verify_custom_server;
use connection::{connect_initial_with_retry, validate_user, write_become_file};
#[cfg(test)]
pub(super) use plan::provisioning_flows;
use plan::{FirstRunStep, first_run_steps, provisioning_vars, reprovision_playbooks};

/// Keys deployed to the managed and administrative accounts by all playbooks.
pub(super) fn public_keys(server: &Server) -> Result<(&str, &str)> {
    let managed_public = server
        .managed_public_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no managed public key".to_string()))?;
    let admin_public = server
        .admin_public_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no admin public key".to_string()))?;

    Ok((managed_public, admin_public))
}

fn active_tunnel(server: &Server) -> Option<&ServerTunnel> {
    server
        .tunnel
        .as_ref()
        .filter(|t| t.tunnel_token.is_some() && t.tunnel_id.is_some())
}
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
/// `record` stores in the team blob how far the access to the host went, before
/// the step that changes it. A run that starts once `admin` opens the host takes
/// that way in from the start, whatever cut the previous one: hardening may have
/// closed the initial access.
///
/// `on_event` keeps this domain code free of any Tauri dependency; the command
/// layer adapts it to the app's event emitter.
pub async fn provision<F, R, Recorded>(
    pool: &SqlitePool,
    server: Server,
    cancel: CancellationToken,
    record: R,
    mut on_event: F,
) -> Result<String>
where
    F: FnMut(ProvisioningEvent),
    R: Fn(HostAccess) -> Recorded,
    Recorded: Future<Output = Result<()>>,
{
    if server.has_admin_access() {
        reprovision(pool, server, cancel, on_event).await?;
        return Ok(MANAGED_USER.to_string());
    }

    // The managed (deploy) and admin keypairs are generated when the server is
    // added; they are what all connections after provisioning use.

    let (managed_public, admin_public) = public_keys(&server)?;
    let managed_private = server
        .managed_private_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no managed private key".to_string()))?;
    let admin_private = server
        .admin_private_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no admin private key".to_string()))?;

    // A materialized tunnel (token present) means we provision zero-trust SSH:
    // install the connector, then close the public SSH port.

    let tunnel = active_tunnel(&server);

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

    let vars = provisioning_vars(managed_public, admin_public, server.sshd_port, tunnel);

    // Drive the first run from an explicit, ordered plan. The ordering is
    // safety-critical, every reachability check must run *before* hardening
    // disables root/password login and (with a tunnel) closes the public SSH
    // port, so it lives in [`first_run_steps`] and is unit-tested in isolation.
    // The loop short-circuits on the first error, so a failed check aborts before
    // `Harden` ever runs, leaving the server reachable for a retry, and a cut past
    // `RecordAdminAccess` leaves it reachable as `admin`. The `?`s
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
                FirstRunStep::RunPrepare | FirstRunStep::Harden => {}
                FirstRunStep::RecordDeployedKeys => record(HostAccess::KeysDeployed).await?,
                FirstRunStep::RecordAdminAccess => record(HostAccess::Admin).await?,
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
                    on_event(ProvisioningEvent::Progress(
                        "Installing the Cloudflare tunnel connector…".to_string(),
                    ));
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
            }
            if let Some(playbook) = step.playbook() {
                let run = PlaybookRun {
                    remote_root: REMOTE_ROOT,
                    playbook,
                    extra_vars: &vars,
                    tags: &[],
                    become_password_file: become_file,
                };
                runner::run_playbook(&ssh, &run, &cancel, &mut on_event).await?;
            }
        }
        Ok::<(), ServerError>(())
    }
    .await;

    if become_file.is_some()
        && let Ok(remove) = transfer::remove_file(&format!("{REMOTE_ROOT}/{BECOME_FILE}"))
    {
        let _ = ssh.exec(&remove).await;
    }
    let _ = ssh.disconnect().await;
    result.map(|()| MANAGED_USER.to_string())
}

/// Re-runs the provisioning playbooks against a `server` that `admin` opens,
/// provisioned or cut before the end of its first run,
/// connecting as that privileged identity (directly, or through the
/// Cloudflare tunnel when the public port is closed) instead of the initial
/// credentials, dead once hardening disabled root and password auth. Re-deploys the deploy/admin users and keys, re-applies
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
    cancel: CancellationToken,
    mut on_event: F,
) -> Result<()>
where
    F: FnMut(ProvisioningEvent),
{
    let (managed_public, admin_public) = public_keys(&server)?;
    let tunnel = active_tunnel(&server);

    let mut vars = provisioning_vars(managed_public, admin_public, server.sshd_port, tunnel);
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
