//! Minimal async SSH client built on `russh`.
//!
//! This is a pure transport primitive: it knows how to open an authenticated
//! session, run a remote command (buffered or streamed), and push a file over
//! SFTP. It deliberately exposes no `russh` types so callers stay decoupled
//! from the underlying implementation.
//!
//! Higher-level concerns — assembling output into lines, parsing Ansible
//! progress, orchestrating a provisioning run — live in the `provisioning`
//! domain module that consumes this client.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use russh::client::{self, Handle};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{PrivateKeyWithHashAlg, decode_secret_key, ssh_key};
use russh::{ChannelMsg, Disconnect};
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::OpenFlags;
use serde::Serialize;
use tokio::io::AsyncWriteExt;

use crate::infra::error::{InfraError, Result};

/// Send a keepalive after this much silence, so long-running playbooks (e.g. a
/// firewall flush that briefly stalls traffic) don't drop the connection.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);

/// Abort a single connection attempt (TCP + SSH handshake) after this long, so
/// an unreachable or half-open host (a VPS still booting) fails fast instead of
/// hanging. Callers that expect a not-yet-ready target retry around this.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// Authentication method for an SSH connection.
pub enum SshAuth {
    /// Password authentication.
    Password(String),
    /// Public-key authentication from a PEM/OpenSSH-encoded private key.
    PrivateKey {
        /// The private key contents (PEM or OpenSSH format).
        pem: String,
        /// Optional passphrase protecting the key.
        passphrase: Option<String>,
    },
    /// Public-key authentication delegated to the local SSH agent. Signing
    /// happens inside the agent; the private key never reaches this process.
    /// `public_key` (OpenSSH format) selects which agent identity to use.
    Agent { public_key: String },
}

/// Parameters required to open an SSH connection.
pub struct SshConfig {
    /// Target host.
    pub host: String,
    /// Target port.
    pub port: u16,
    /// Remote username.
    pub username: String,
    /// Authentication method.
    pub auth: SshAuth,
}

/// A freshly generated SSH keypair, in OpenSSH text formats.
pub struct GeneratedKeypair {
    /// OpenSSH-formatted private key (PEM).
    pub private_openssh: String,
    /// `authorized_keys`-formatted public key (`ssh-ed25519 AAAA... `).
    pub public_openssh: String,
}

/// A public-key identity held by the local SSH agent, for selection in the UI.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SshAgentIdentity {
    /// OpenSSH-formatted public key (`ssh-ed25519 AAAA... comment`).
    pub public_key: String,
    /// Comment the agent reports for this identity (often the key's path/email).
    pub comment: String,
    /// SHA-256 fingerprint (`SHA256:...`), shown to disambiguate keys.
    pub fingerprint: String,
}

// The agent stream is kept a concrete type per platform on purpose: a boxed
// `dyn AgentStream` trait object held across an await trips a `Send` inference
// limitation (rustc #102211) once the future reaches the Tauri command layer.

/// Lists the public-key identities currently held by the local SSH agent.
/// Certificates are skipped since only public-key auth is supported here.
#[cfg(unix)]
pub async fn list_agent_identities() -> Result<Vec<SshAgentIdentity>> {
    let mut agent = AgentClient::connect_env().await.map_err(ssh_err)?;
    agent_identities(&mut agent).await
}

#[cfg(windows)]
pub async fn list_agent_identities() -> Result<Vec<SshAgentIdentity>> {
    if let Ok(mut agent) = AgentClient::connect_named_pipe(OPENSSH_AGENT_PIPE).await {
        return agent_identities(&mut agent).await;
    }
    let mut agent = AgentClient::connect_pageant().await.map_err(ssh_err)?;
    agent_identities(&mut agent).await
}

/// Reads and formats the agent's public-key identities.
async fn agent_identities<S>(agent: &mut AgentClient<S>) -> Result<Vec<SshAgentIdentity>>
where
    S: AgentStream + Unpin + Send + 'static,
{
    agent
        .request_identities()
        .await
        .map_err(ssh_err)?
        .into_iter()
        .filter_map(|id| match id {
            AgentIdentity::PublicKey { key, comment } => Some((key, comment)),
            AgentIdentity::Certificate { .. } => None,
        })
        .map(|(key, comment)| {
            Ok(SshAgentIdentity {
                public_key: key.to_openssh().map_err(ssh_err)?,
                comment,
                fingerprint: key.fingerprint(ssh_key::HashAlg::Sha256).to_string(),
            })
        })
        .collect()
}

/// OpenSSH-for-Windows agent named pipe.
#[cfg(windows)]
const OPENSSH_AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

/// Generates an Ed25519 keypair. Seeded from the OS CSPRNG via `getrandom`,
/// which avoids depending on a specific `rand_core` version.
pub fn generate_ed25519_keypair() -> Result<GeneratedKeypair> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(ssh_err)?;

    let private = ssh_key::PrivateKey::from(ssh_key::private::Ed25519Keypair::from_seed(&seed));
    let private_openssh = private
        .to_openssh(ssh_key::LineEnding::LF)
        .map_err(ssh_err)?
        .to_string();
    let public_openssh = private.public_key().to_openssh().map_err(ssh_err)?;

    Ok(GeneratedKeypair {
        private_openssh,
        public_openssh,
    })
}

/// Buffered result of a remote command.
#[derive(Debug, Clone)]
pub struct CommandOutput {
    /// Process exit code (0 on success).
    pub exit_code: i32,
    /// Captured standard output (lossy UTF-8).
    pub stdout: String,
    /// Captured standard error (lossy UTF-8).
    pub stderr: String,
}

impl CommandOutput {
    /// Whether the command exited successfully.
    pub fn success(&self) -> bool {
        self.exit_code == 0
    }
}

/// A chunk emitted by a streaming command. Chunks are raw bytes as received and
/// are not guaranteed to be line- or UTF-8-aligned; the consumer assembles and
/// decodes them.
pub enum SshChunk {
    /// Bytes received on standard output.
    Stdout(Vec<u8>),
    /// Bytes received on standard error.
    Stderr(Vec<u8>),
}

/// Accepts any host key.
///
/// Provisioning targets are freshly created VPS whose host keys are unknown
/// ahead of time, mirroring `StrictHostKeyChecking=no` from the legacy app.
struct AcceptAnyKey;

impl client::Handler for AcceptAnyKey {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &ssh_key::PublicKey,
    ) -> std::result::Result<bool, Self::Error> {
        Ok(true)
    }
}

/// An authenticated SSH session.
pub struct SshClient {
    handle: Handle<AcceptAnyKey>,
    /// A transport proxy (e.g. `cloudflared access ssh`) bridging this session's
    /// stdio to the target. Kept alive for the session's lifetime and killed on
    /// drop (`kill_on_drop`). `None` for a direct TCP connection.
    transport: Option<tokio::process::Child>,
}

impl SshClient {
    /// Opens a TCP connection to `host:port` and authenticates.
    pub async fn connect(config: SshConfig) -> Result<Self> {
        let SshConfig {
            host,
            port,
            username,
            auth,
        } = config;

        // Bound the TCP connect + SSH handshake so an unreachable or half-open
        // host fails fast instead of hanging; the provisioning layer retries
        // around this while a freshly created VPS finishes booting.
        let connect = client::connect(build_config(), (host.as_str(), port), AcceptAnyKey);
        let mut handle = tokio::time::timeout(CONNECT_TIMEOUT, connect)
            .await
            .map_err(|_| InfraError::Ssh(format!("connection to {host}:{port} timed out")))?
            .map_err(ssh_err)?;
        authenticate(&mut handle, &username, auth).await?;

        Ok(Self {
            handle,
            transport: None,
        })
    }

    /// Opens an SSH session over the stdio of a spawned proxy command instead of
    /// a direct TCP socket. The proxy (e.g. `cloudflared access ssh --hostname
    /// H`) bridges its stdin/stdout to the target's SSH port; russh speaks SSH
    /// over that duplex stream. The child is kept alive for the session and
    /// killed on drop.
    ///
    /// This is how the app reaches a server after the Cloudflare tunnel lockdown
    /// closes the public SSH port: the tunnel routes to `localhost:22` on the
    /// target (loopback, never firewalled), so SSH stays reachable through it.
    pub async fn connect_via(
        program: &Path,
        args: &[String],
        username: &str,
        auth: SshAuth,
    ) -> Result<Self> {
        let mut child = tokio::process::Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // cloudflared logs to stderr; discard it so a full pipe never stalls
            // the proxy, and so its chatter doesn't mix into the SSH stream.
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| InfraError::Ssh(format!("failed to start SSH proxy: {e}")))?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| InfraError::Ssh("SSH proxy stdout unavailable".to_string()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| InfraError::Ssh("SSH proxy stdin unavailable".to_string()))?;
        let stream = tokio::io::join(stdout, stdin);

        let connect = client::connect_stream(build_config(), stream, AcceptAnyKey);
        let mut handle = tokio::time::timeout(CONNECT_TIMEOUT, connect)
            .await
            .map_err(|_| InfraError::Ssh("SSH proxy connection timed out".to_string()))?
            .map_err(ssh_err)?;
        authenticate(&mut handle, username, auth).await?;

        Ok(Self {
            handle,
            transport: Some(child),
        })
    }

    /// Runs a command and buffers its full output.
    pub async fn exec(&self, command: &str) -> Result<CommandOutput> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = self
            .exec_streaming(command, |chunk| match chunk {
                SshChunk::Stdout(bytes) => stdout.extend_from_slice(&bytes),
                SshChunk::Stderr(bytes) => stderr.extend_from_slice(&bytes),
            })
            .await?;

        Ok(CommandOutput {
            exit_code,
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }

    /// Runs a command, forwarding output chunks to `on_chunk` as they arrive,
    /// and returns the exit code.
    pub async fn exec_streaming<F>(&self, command: &str, mut on_chunk: F) -> Result<i32>
    where
        F: FnMut(SshChunk),
    {
        let mut channel = self.handle.channel_open_session().await.map_err(ssh_err)?;
        channel.exec(true, command).await.map_err(ssh_err)?;

        let mut exit_code = None;
        // Loop until the channel fully closes; the exit status may arrive
        // before or after the final data, so we don't break early.
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => on_chunk(SshChunk::Stdout(data.to_vec())),
                ChannelMsg::ExtendedData { data, ext } if ext == SSH_EXTENDED_DATA_STDERR => {
                    on_chunk(SshChunk::Stderr(data.to_vec()));
                }
                ChannelMsg::ExitStatus { exit_status } => exit_code = Some(exit_status),
                _ => {}
            }
        }

        Ok(exit_code.unwrap_or_default() as i32)
    }

    /// Writes `data` to `remote_path` over SFTP, creating or truncating it.
    pub async fn upload(&self, remote_path: &str, data: &[u8]) -> Result<()> {
        let channel = self.handle.channel_open_session().await.map_err(ssh_err)?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(ssh_err)?;

        let sftp = SftpSession::new(channel.into_stream())
            .await
            .map_err(ssh_err)?;
        let mut file = sftp
            .open_with_flags(
                remote_path,
                OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::TRUNCATE,
            )
            .await
            .map_err(ssh_err)?;
        file.write_all(data).await.map_err(ssh_err)?;
        file.shutdown().await.map_err(ssh_err)?;

        Ok(())
    }

    /// Closes the session, sending a clean disconnect to the server, and tears
    /// down the transport proxy (if any).
    pub async fn disconnect(mut self) -> Result<()> {
        self.handle
            .disconnect(Disconnect::ByApplication, "", "en")
            .await
            .map_err(ssh_err)?;
        if let Some(mut child) = self.transport.take() {
            let _ = child.start_kill();
        }
        Ok(())
    }
}

/// `SSH_EXTENDED_DATA_STDERR` data type code (RFC 4254 §5.2).
const SSH_EXTENDED_DATA_STDERR: u32 = 1;

fn build_config() -> Arc<client::Config> {
    Arc::new(client::Config {
        keepalive_interval: Some(KEEPALIVE_INTERVAL),
        ..Default::default()
    })
}

async fn authenticate(
    handle: &mut Handle<AcceptAnyKey>,
    username: &str,
    auth: SshAuth,
) -> Result<()> {
    let result = match auth {
        SshAuth::Password(password) => handle
            .authenticate_password(username, password)
            .await
            .map_err(ssh_err)?,
        SshAuth::PrivateKey { pem, passphrase } => {
            let key = decode_secret_key(&pem, passphrase.as_deref()).map_err(ssh_err)?;
            let hash_alg = handle
                .best_supported_rsa_hash()
                .await
                .map_err(ssh_err)?
                .flatten();
            handle
                .authenticate_publickey(
                    username,
                    PrivateKeyWithHashAlg::new(Arc::new(key), hash_alg),
                )
                .await
                .map_err(ssh_err)?
        }
        SshAuth::Agent { public_key } => {
            authenticate_with_agent(handle, username, public_key).await?
        }
    };

    if result.success() {
        Ok(())
    } else {
        Err(InfraError::Ssh("authentication failed".to_string()))
    }
}

/// Authenticates by delegating signing to the local SSH agent for the identity
/// identified by `public_key` (OpenSSH format). Connecting to the agent is
/// platform-specific; the actual auth is shared via [`auth_via_agent`].
#[cfg(unix)]
async fn authenticate_with_agent(
    handle: &mut Handle<AcceptAnyKey>,
    username: &str,
    public_key: String,
) -> Result<client::AuthResult> {
    let mut agent = AgentClient::connect_env().await.map_err(ssh_err)?;
    auth_via_agent(handle, username, public_key, &mut agent).await
}

#[cfg(windows)]
async fn authenticate_with_agent(
    handle: &mut Handle<AcceptAnyKey>,
    username: &str,
    public_key: String,
) -> Result<client::AuthResult> {
    if let Ok(mut agent) = AgentClient::connect_named_pipe(OPENSSH_AGENT_PIPE).await {
        return auth_via_agent(handle, username, public_key, &mut agent).await;
    }
    let mut agent = AgentClient::connect_pageant().await.map_err(ssh_err)?;
    auth_via_agent(handle, username, public_key, &mut agent).await
}

/// Confirms the agent holds `public_key`, then authenticates `handle` by having
/// the agent sign the challenge. Generic over the concrete agent stream so no
/// `dyn` trait object is held across an await (see #102211 note above).
async fn auth_via_agent<S>(
    handle: &mut Handle<AcceptAnyKey>,
    username: &str,
    public_key: String,
    agent: &mut AgentClient<S>,
) -> Result<client::AuthResult>
where
    S: AgentStream + Unpin + Send + 'static,
{
    let key = ssh_key::PublicKey::from_openssh(&public_key).map_err(ssh_err)?;

    // Confirm the agent holds this identity, for a clear error otherwise.
    // Match on fingerprint (key data) since comments may differ.
    let target = key.fingerprint(ssh_key::HashAlg::Sha256);
    let present = agent
        .request_identities()
        .await
        .map_err(ssh_err)?
        .iter()
        .any(|id| id.public_key().fingerprint(ssh_key::HashAlg::Sha256) == target);
    if !present {
        return Err(InfraError::Ssh(
            "selected key is not loaded in the SSH agent (run `ssh-add`)".to_string(),
        ));
    }

    let hash_alg = handle
        .best_supported_rsa_hash()
        .await
        .map_err(ssh_err)?
        .flatten();
    handle
        .authenticate_publickey_with(username, key, hash_alg, agent)
        .await
        .map_err(ssh_err)
}

fn ssh_err(e: impl std::fmt::Display) -> InfraError {
    InfraError::Ssh(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_output_success_reflects_exit_code() {
        let make = |code| CommandOutput {
            exit_code: code,
            stdout: String::new(),
            stderr: String::new(),
        };
        assert!(make(0).success());
        assert!(!make(1).success());
    }

    #[test]
    fn build_config_enables_keepalive() {
        let config = build_config();
        assert_eq!(config.keepalive_interval, Some(KEEPALIVE_INTERVAL));
    }

    #[test]
    fn ssh_err_wraps_display_into_ssh_variant() {
        let err = ssh_err("boom");
        assert!(matches!(err, InfraError::Ssh(msg) if msg == "boom"));
    }

    #[test]
    fn generated_keypair_is_valid_and_parseable() {
        let keypair = generate_ed25519_keypair().unwrap();
        assert!(keypair.public_openssh.starts_with("ssh-ed25519 "));
        assert!(keypair.private_openssh.contains("OPENSSH PRIVATE KEY"));
        // The private key must parse via the same path used for authentication.
        assert!(decode_secret_key(&keypair.private_openssh, None).is_ok());
    }
}
