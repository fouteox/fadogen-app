//! Runs Ansible playbooks against an **already-provisioned** server.
//!
//! After the initial provisioning run, root and password auth are disabled and
//! (with a tunnel) the public SSH port is closed. The only remaining way in is
//! the key-only, passwordless-sudo `admin` user — reached directly by key, or
//! through the Cloudflare tunnel via the bundled `cloudflared` when the port is
//! shut. This module reconnects as `admin`, re-uploads the playbook bundle into
//! its home, ensures the Ansible runtime, and runs a playbook.
//!
//! It is the shared foundation for every post-provision operation (configuring a
//! Traefik DNS provider, future re-provisioning): each only differs in the
//! playbook and its variables.

use std::collections::BTreeMap;

use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;

use super::model::ProvisioningEvent;
use super::runner::{self, PlaybookRun};
use super::service::{ADMIN_USER, REMOTE_ROOT};
use super::{assets, bootstrap, known_hosts, shell_quote, transfer};
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::teams::model::Server;
use crate::infra::error::InfraError;
use crate::infra::ssh::{SshAuth, SshClient, SshConfig};

/// A sensitive value written to a 0600 file on the target, never passed on argv.
///
/// `var_name` is set, in the playbook's extra-vars, to the file's **absolute**
/// path on the target — modules like `docker_secret`'s `data_src` resolve paths
/// against their own temp working directory, so a relative path would not work.
pub struct SecretFile {
    /// Path relative to [`REMOTE_ROOT`] where the file is written.
    pub relative_path: String,
    /// File contents.
    pub contents: String,
    /// Extra-var name to set to the file's absolute path on the target.
    pub var_name: String,
}

/// Connects to an already-provisioned `server` as the `admin` user — directly by
/// key, or through the Cloudflare tunnel (`cloudflared access ssh`) when the
/// public SSH port has been closed.
async fn connect_admin(pool: &SqlitePool, server: &Server) -> Result<SshClient> {
    let admin_private = server
        .admin_private_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no admin private key".to_string()))?;
    connect_as(pool, server, ADMIN_USER, admin_private).await
}

/// Connects to an already-provisioned `server` as `username` with `private_key` —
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
    let output = ssh.exec("echo \"$HOME\"").await?;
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
    on_event(ProvisioningEvent::Progress(
        "Connecting to the server as admin…".to_string(),
    ));
    let ssh = connect_admin(pool, server).await?;

    on_event(ProvisioningEvent::Progress(
        "Uploading playbooks to the server…".to_string(),
    ));
    transfer::upload_files(&ssh, REMOTE_ROOT, &assets::bundle()).await?;

    // Build absolute paths for secret files (data_src needs them) and stage each
    // as a 0600 file, then expose its path through the requested variable.
    let mut vars = extra_vars.clone();
    let mut written: Vec<String> = Vec::new();
    if !secret_files.is_empty() {
        let home = resolve_home(&ssh).await?;
        for secret in secret_files {
            let rel = format!("{REMOTE_ROOT}/{}", secret.relative_path);
            ssh.upload(&rel, secret.contents.as_bytes()).await?;
            let chmod = ssh
                .exec(&format!("chmod 600 {}", shell_quote(&rel)))
                .await?;
            if !chmod.success() {
                let _ = ssh.disconnect().await;
                return Err(InfraError::Ssh(format!(
                    "failed to secure secret file (exit {})",
                    chmod.exit_code
                ))
                .into());
            }
            vars.insert(secret.var_name.clone(), format!("{home}/{rel}"));
            written.push(rel);
        }
    }

    // Bootstrap and playbooks share one guarded block so any failure after the
    // secret files are written still falls through to the cleanup loop below.
    let result = async {
        on_event(ProvisioningEvent::Progress(
            "Installing the Ansible runtime on the server…".to_string(),
        ));
        bootstrap::ensure_ansible(&ssh, None).await?;
        on_event(ProvisioningEvent::Progress(
            "Installing Ansible roles and collections…".to_string(),
        ));
        bootstrap::ensure_roles(&ssh, REMOTE_ROOT).await?;

        for playbook in playbooks {
            let run = PlaybookRun {
                remote_root: REMOTE_ROOT,
                playbook,
                extra_vars: &vars,
                tags: &[],
                become_password_file: None,
            };
            runner::run_playbook(&ssh, &run, cancel, &mut *on_event).await?;
        }
        Ok(())
    }
    .await;

    for rel in &written {
        let _ = ssh.exec(&format!("rm -f {}", shell_quote(rel))).await;
    }
    let _ = ssh.disconnect().await;
    result
}
