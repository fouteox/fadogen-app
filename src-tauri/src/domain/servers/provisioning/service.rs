//! Orchestrates an end-to-end provisioning run against a target server.

use std::collections::BTreeMap;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::model::ProvisioningEvent;
use super::runner::{self, PlaybookRun};
use super::{assets, bootstrap, transfer};
use crate::domain::servers::model::AddCustomServerParams;
use crate::domain::teams::model::Server;
use crate::infra::error::{InfraError, Result};
use crate::infra::ssh::{SshAuth, SshClient, SshConfig};

/// Where the playbook bundle is uploaded on the target. Relative to the
/// connecting user's home, so creating it needs no elevated permissions.
pub(crate) const REMOTE_ROOT: &str = ".spin/ansible";

const PREPARE_SSH_PLAYBOOK: &str = "playbooks/prepare-ssh.yml";
const PROVISION_PLAYBOOK: &str = "playbooks/provision-server.yml";
const CLOUDFLARE_TUNNEL_PLAYBOOK: &str = "playbooks/cloudflare-tunnel.yml";

/// 0600 file (relative to `REMOTE_ROOT`) holding the sudo password for Ansible.
const BECOME_FILE: &str = ".become-pass";

/// The dedicated non-root user the app always creates and manages. Not
/// configurable — every provisioned server is managed through `deploy`.
pub const MANAGED_USER: &str = "deploy";

/// The dedicated privileged automation user (key-only, passwordless sudo, never
/// root) created on every server. Used for privileged operations the docker-only
/// `deploy` user cannot perform — closing the SSH port behind a tunnel, and
/// re-provisioning.
pub const ADMIN_USER: &str = "admin";

/// Keep retrying the initial connection for this long: a freshly created VPS
/// often assigns its IP before sshd starts accepting connections.
const INITIAL_CONNECT_DEADLINE: Duration = Duration::from_secs(180);

/// Keep retrying the tunnel verification for this long: a freshly created CNAME
/// + connector takes a moment to register at Cloudflare's edge.
const TUNNEL_VERIFY_DEADLINE: Duration = Duration::from_secs(120);

/// Delay between connection/verification attempts.
const CONNECT_RETRY_DELAY: Duration = Duration::from_secs(5);

/// Provisions `server` end-to-end and returns the managed username future
/// operations should connect as (always [`MANAGED_USER`]).
///
/// Connect with the server's **initial** credentials (the first connection),
/// install the Ansible runtime + Galaxy roles, then **always** create the
/// dedicated `deploy` user and deploy the server's managed public key. User
/// creation runs via `sudo` — a no-op when connected as root, and using the
/// sudo password (or passwordless sudo) otherwise.
///
/// The managed user is verified reachable by the managed key *before* hardening
/// disables root/password login, so a broken deployment aborts safely. Finally
/// the hardening playbook runs.
///
/// `on_event` keeps this domain code free of any Tauri dependency; the command
/// layer adapts it to the app's event emitter.
pub async fn provision<F>(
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
        .ok_or_else(|| InfraError::Ssh("server has no managed public key".to_string()))?;
    let managed_private = server
        .managed_private_key
        .as_deref()
        .ok_or_else(|| InfraError::Ssh("server has no managed private key".to_string()))?;
    let admin_public = server
        .admin_public_key
        .as_deref()
        .ok_or_else(|| InfraError::Ssh("server has no admin public key".to_string()))?;
    let admin_private = server
        .admin_private_key
        .as_deref()
        .ok_or_else(|| InfraError::Ssh("server has no admin private key".to_string()))?;

    // A materialized tunnel (token present) means we provision zero-trust SSH:
    // install the connector, then close the public SSH port.
    let tunnel = server
        .tunnel
        .as_ref()
        .filter(|t| t.tunnel_token.is_some() && t.tunnel_id.is_some());

    let ssh = connect_initial_with_retry(&server, &cancel, &mut on_event).await?;

    // Upload the bundle first so the sudo-password file can live under it.
    on_event(ProvisioningEvent::Progress(
        "Uploading playbooks to the server…".to_string(),
    ));
    transfer::upload_files(&ssh, REMOTE_ROOT, &assets::bundle()).await?;

    // Provide the sudo password (if any) via a 0600 file so it never appears in
    // argv — used both by the `apt` step in bootstrap and by the playbooks.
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

    on_event(ProvisioningEvent::Progress(
        "Installing the Ansible runtime on the server…".to_string(),
    ));
    bootstrap::ensure_ansible(&ssh, bootstrap_become.as_deref()).await?;
    on_event(ProvisioningEvent::Progress(
        "Installing Ansible roles and collections…".to_string(),
    ));
    bootstrap::ensure_roles(&ssh, REMOTE_ROOT).await?;

    // First provisioning never has DNS providers yet (they are added later).
    let vars = provisioning_vars(managed_public, admin_public, tunnel, &[], None);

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

    // The `?`s return from this block (not the function), so the sudo-password
    // file is always cleaned up below regardless of where a step fails.
    let result = async {
        // Create the deploy + admin users and deploy their keys.
        runner::run_playbook(&ssh, &prepare, &cancel, &mut on_event).await?;
        // Fail-safe: confirm both managed identities are reachable by key before
        // hardening disables root/password login.
        on_event(ProvisioningEvent::Progress(
            "Verifying the deploy and admin users are reachable…".to_string(),
        ));
        validate_user(&server, MANAGED_USER, managed_private).await?;
        validate_user(&server, ADMIN_USER, admin_private).await?;

        if let Some(t) = tunnel {
            // Install the cloudflared connector (token-based) on the target.
            on_event(ProvisioningEvent::Progress(
                "Installing the Cloudflare tunnel connector…".to_string(),
            ));
            runner::run_playbook(&ssh, &tunnel_install, &cancel, &mut on_event).await?;
            // Fail-safe: confirm privileged access still works THROUGH the tunnel
            // before the firewall closes the public SSH port (otherwise a broken
            // tunnel would lock the server out of all remote management).
            on_event(ProvisioningEvent::Progress(
                "Verifying the Cloudflare tunnel (admin access)…".to_string(),
            ));
            verify_admin_via_tunnel(&t.ssh_hostname(), admin_private, &cancel).await?;
        }

        // Harden the server; with a tunnel, this also closes the public SSH port
        // (the established session survives — ESTABLISHED,RELATED is accepted).
        runner::run_playbook(&ssh, &provision, &cancel, &mut on_event).await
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

/// Builds the Ansible extra-vars shared by the provisioning playbooks (managed +
/// admin users/keys, `ansible_user`, tunnel state). Used by both the first-run
/// [`provision`] and [`reprovision`].
fn provisioning_vars(
    managed_public: &str,
    admin_public: &str,
    tunnel: Option<&crate::domain::teams::model::ServerTunnel>,
    dns_providers: &[String],
    acme_email: Option<&str>,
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
    // Playbooks run on-target via `-c local`, so the SSH connection variable
    // `ansible_user` (used by the traefik role to own its files) is undefined.
    // Supply it explicitly as the managed user.
    vars.insert("ansible_user".to_string(), MANAGED_USER.to_string());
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
    }
    // Already-configured DNS providers (re-provisioning only): re-render the same
    // Traefik certificatesResolvers so the static config matches what's running
    // (docker_config stays a no-op) and the resolvers are preserved.
    if !dns_providers.is_empty() {
        vars.insert("dns_providers".to_string(), dns_providers.join(","));
        if let Some(email) = acme_email {
            vars.insert("acme_email".to_string(), email.to_string());
        }
    }
    vars
}

/// Re-runs the provisioning playbooks against an already-provisioned `server`,
/// connecting as the privileged `admin` identity (directly, or through the
/// Cloudflare tunnel when the public port is closed) instead of the initial
/// credentials — which `mark_provisioned` wiped once hardening disabled root and
/// password auth. Re-deploys the deploy/admin users + keys, re-installs the
/// tunnel connector (if any), and re-applies hardening + Docker/Swarm/Traefik.
/// Every playbook is idempotent.
pub async fn reprovision<F>(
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
        .ok_or_else(|| InfraError::Ssh("server has no managed public key".to_string()))?;
    let admin_public = server
        .admin_public_key
        .as_deref()
        .ok_or_else(|| InfraError::Ssh("server has no admin public key".to_string()))?;

    let tunnel = server
        .tunnel
        .as_ref()
        .filter(|t| t.tunnel_token.is_some() && t.tunnel_id.is_some());

    // Re-rendering the existing DNS resolvers needs the ACME email; refuse rather
    // than emit a broken config if it went missing since the providers were added.
    if !server.traefik_dns_providers.is_empty() && acme_email.as_deref().is_none_or(str::is_empty) {
        return Err(InfraError::Ssh(
            "server has DNS providers configured but no ACME email is set".to_string(),
        ));
    }

    let mut vars = provisioning_vars(
        managed_public,
        admin_public,
        tunnel,
        &server.traefik_dns_providers,
        acme_email.as_deref(),
    );
    // Re-provisioning re-runs the firewall rebuild against an already-running
    // Docker; signal provision-server.yml to restart Docker so it reprograms its
    // iptables chains before redeploying Traefik.
    vars.insert("is_reprovision".to_string(), "true".to_string());

    // Order matters: the hardening playbook closes the public SSH port (with a
    // tunnel) and must run LAST so the established admin session survives it
    // (ESTABLISHED,RELATED + loopback), exactly like the first run.
    let mut playbooks = vec![PREPARE_SSH_PLAYBOOK];
    if tunnel.is_some() {
        playbooks.push(CLOUDFLARE_TUNNEL_PLAYBOOK);
    }
    playbooks.push(PROVISION_PLAYBOOK);

    super::post_provision::run_playbooks_as_admin(
        &server,
        &playbooks,
        &vars,
        &[],
        &cancel,
        &mut on_event,
    )
    .await
}

/// Opens the initial connection, retrying while the host refuses or times out:
/// a freshly created VPS commonly assigns its IP before sshd accepts
/// connections. Honors `cancel` so the wait can be aborted, and reports
/// progress so the UI isn't frozen while waiting.
async fn connect_initial_with_retry<F>(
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
        match SshClient::connect(initial_config(server)?).await {
            Ok(ssh) => return Ok(ssh),
            Err(e) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(e);
                }
                on_event(ProvisioningEvent::Progress(format!(
                    "Server not ready yet — retrying SSH connection (attempt {attempt})…"
                )));
                tokio::select! {
                    () = cancel.cancelled() => {
                        return Err(InfraError::Ssh(
                            "provisioning cancelled while waiting for the server".to_string(),
                        ));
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
        )))
    }
}

/// Opens a short-lived direct connection as `user` with the deployed key and
/// confirms it lands on that user, validating the key deployment.
async fn validate_user(server: &Server, user: &str, private_key: &str) -> Result<()> {
    let config = SshConfig {
        host: server.ip.clone(),
        port: server.port.unwrap_or(22),
        username: user.to_string(),
        auth: SshAuth::PrivateKey {
            pem: private_key.to_string(),
            passphrase: None,
        },
    };
    let ssh = SshClient::connect(config)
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
        )))
    }
}

/// Confirms privileged access works through the Cloudflare tunnel: connects as
/// `admin` over `cloudflared access ssh --hostname <ssh_hostname>` and checks it
/// lands on `admin`. Retried until [`TUNNEL_VERIFY_DEADLINE`] since a freshly
/// created CNAME + connector takes a moment to register at Cloudflare's edge.
/// Run *before* the firewall closes the public SSH port, so a broken tunnel
/// aborts safely instead of locking the server out of all remote management.
async fn verify_admin_via_tunnel(
    ssh_hostname: &str,
    admin_private: &str,
    cancel: &CancellationToken,
) -> Result<()> {
    let program = crate::infra::paths::cloudflared_binary_path()?;
    if !program.exists() {
        return Err(InfraError::Ssh(
            "cloudflared binary not found; cannot verify the tunnel".to_string(),
        ));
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
        let attempt_error = match SshClient::connect_via(&program, &args, ADMIN_USER, auth).await {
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
            )));
        }
        tokio::select! {
            () = cancel.cancelled() => {
                return Err(InfraError::Ssh(
                    "provisioning cancelled while verifying the tunnel".to_string(),
                ));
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
        (None, None, None) => Err(InfraError::Ssh(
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
            return Err(InfraError::Ssh(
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
        return Err(InfraError::Ssh(
            "sudo requires a password — provide a sudo password or enable passwordless sudo"
                .to_string(),
        ));
    };

    // Feed the password to `sudo -S` via a 0600 file so it never appears in argv.
    const CHECK_FILE: &str = ".spin-sudo-check";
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
        Err(InfraError::Ssh("sudo password was rejected".to_string()))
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
}
