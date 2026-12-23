use super::*;
/// Opens the initial connection, retrying while the host refuses or times out:
/// a freshly created VPS commonly assigns its IP before sshd accepts
/// connections. Honors `cancel` so the wait can be aborted, and reports
/// progress so the UI isn't frozen while waiting.
pub(super) async fn connect_initial_with_retry<F>(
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
        match connect_initial(pool, server).await {
            Ok(ssh) => return Ok(ssh),
            Err(e) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(e);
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

/// Opens one connection with the server's initial credentials.
pub(in crate::domain::servers::provisioning) async fn connect_initial(
    pool: &SqlitePool,
    server: &Server,
) -> Result<SshClient> {
    known_hosts::connect_with_tofu(pool, &server.id, initial_config(server)?)
        .await
        .map_err(ServerError::from)
}

/// Writes `password` to the 0600 become-password file over SFTP (no argv
/// exposure), so Ansible can read it via `--become-password-file`.
pub(super) async fn write_become_file(ssh: &SshClient, password: &str) -> Result<()> {
    let path = format!("{REMOTE_ROOT}/{BECOME_FILE}");
    ssh.upload(&path, password.as_bytes()).await?;
    let output = ssh.exec(&transfer::make_private(&path)?).await?;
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
pub(super) async fn validate_user(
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
    let output = ssh.exec(&Script::from_code("id -un")).await?;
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
                let output = ssh.exec(&Script::from_code("id -un")).await;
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
pub(super) fn select_auth(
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
/// with bad credentials never lands in the UI. Returns the port sshd listens on
/// there, which a router in front of the host may make differ from the given one.
pub async fn verify_custom_server(params: &AddCustomServerParams) -> Result<u16> {
    let auth = select_auth(
        params.agent_public_key.as_deref(),
        None,
        params.password.as_deref(),
    )
    .map_err(|_| {
        ServerError::Validation(
            "no SSH credentials provided (select an agent key or a password)".into(),
        )
    })?;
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
    let result = async {
        verify_root_access(&ssh, params.sudo_password.as_deref()).await?;
        listening_port(&ssh).await
    }
    .await;
    let _ = ssh.disconnect().await;
    result
}

/// The port of the host that this session reached: the last field of the
/// `SSH_CONNECTION` sshd gives every session, client address and port first.
pub(super) async fn listening_port(ssh: &SshClient) -> Result<u16> {
    let output = ssh
        .exec(&Script::from_code("printf '%s\\n' \"$SSH_CONNECTION\""))
        .await?;
    output
        .stdout
        .split_whitespace()
        .nth(3)
        .and_then(|port| port.parse().ok())
        .ok_or_else(|| {
            InfraError::Ssh("could not read the port sshd listens on".to_string()).into()
        })
}

/// Confirms root is reachable: directly, via passwordless sudo, or via the
/// supplied sudo password (fed through a pipe, never argv nor a file).
async fn verify_root_access(ssh: &SshClient, sudo_password: Option<&str>) -> Result<()> {
    if ssh.exec(&Script::from_code("id -un")).await?.stdout.trim() == "root" {
        return Ok(());
    }

    let passwordless = ssh.exec(&Script::from_code("sudo -n id -un")).await?;
    if passwordless.success() && passwordless.stdout.trim() == "root" {
        return Ok(());
    }

    let Some(password) = sudo_password else {
        return Err(ServerError::Validation(
            "sudo requires a password: provide a sudo password or enable passwordless sudo"
                .to_string(),
        ));
    };

    // The password reaches `sudo -S` through a pipe from the shell's own
    // `printf`, a builtin: it never appears in an argv nor in a file.
    let mut check = Script::new();
    check.var("SUDO_PASSWORD", password)?;
    check.line("printf '%s\\n' \"$SUDO_PASSWORD\" | sudo -S -k id -un");
    let output = ssh.exec(&check).await;

    if output?.stdout.trim() == "root" {
        Ok(())
    } else {
        Err(InfraError::Ssh("sudo password was rejected".to_string()).into())
    }
}
