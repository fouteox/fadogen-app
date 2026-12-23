//! Minimal async SSH client built on `russh`.
//!
//! This is a pure transport primitive: it knows how to open an authenticated
//! session, run a remote command (buffered or streamed), and push a file over
//! SFTP. It deliberately exposes no `russh` types so callers stay decoupled
//! from the underlying implementation.
//!
//! Higher-level concerns, assembling output into lines, parsing Ansible
//! progress, orchestrating a provisioning run, live in the `provisioning`
//! domain module that consumes this client.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use russh::Disconnect;
use russh::client::{self, Handle};
use russh::keys::{PublicKeyOrCertificate, ssh_key};
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::OpenFlags;
use tokio::io::AsyncWriteExt;

use crate::infra::error::{InfraError, Result};
use crate::shared::shell::Script;

/// Send a keepalive after this much silence, so long-running playbooks (e.g. a
/// firewall flush that briefly stalls traffic) don't drop the connection.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);

/// Abort a single connection attempt (TCP + SSH handshake) after this long, so
/// an unreachable or half-open host (a VPS still booting) fails fast instead of
/// hanging. Callers that expect a not-yet-ready target retry around this.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

mod authentication;
mod channel;
mod launcher;
use authentication::authenticate;
pub use authentication::{
    SshAgentIdentity, generate_ed25519_keypair, list_agent_identities, public_key_from_private,
};
pub use channel::{CommandOutput, SessionChannel, SshChunk};
#[cfg(all(test, unix))]
pub(crate) use launcher::run_like_a_server;
use launcher::{LAUNCHER, frame};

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
    /// Expected server host-key fingerprint (`SHA256:...`) for trust-on-first-use
    /// verification. `Some` rejects the connection if the server presents a
    /// different key (MITM protection on reconnects); `None` is first contact,
    /// the key is accepted and captured (read back via
    /// [`SshClient::host_key_fingerprint`]) so the caller can pin it.
    pub expected_host_key: Option<String>,
}

/// Trust-on-first-use host-key verifier.
///
/// Captures the server's host-key fingerprint during the handshake. On first
/// contact (`expected` is `None`) it accepts any key, provisioning targets are
/// freshly created VPS whose host keys are unknown ahead of time, and the
/// caller pins the captured fingerprint. On later connections (`expected` is
/// `Some`) it accepts only the pinned key, so a changed host key (a possible
/// MITM) fails the handshake.
struct HostKeyVerifier {
    expected: Option<String>,
    captured: Arc<std::sync::Mutex<Option<String>>>,
}

impl client::Handler for HostKeyVerifier {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        let fingerprint = server_public_key
            .public_key()
            .fingerprint(ssh_key::HashAlg::Sha256)
            .to_string();
        if let Ok(mut guard) = self.captured.lock() {
            *guard = Some(fingerprint.clone());
        }
        match &self.expected {
            // A fingerprint is a public value, so a plain comparison is fine.
            Some(expected) => Ok(*expected == fingerprint),
            None => Ok(true),
        }
    }
}

/// An authenticated SSH session.
pub struct SshClient {
    handle: Handle<HostKeyVerifier>,
    /// A transport proxy (e.g. `cloudflared access ssh`) bridging this session's
    /// stdio to the target. Kept alive for the session's lifetime and killed on
    /// drop (`kill_on_drop`). `None` for a direct TCP connection.
    transport: Option<tokio::process::Child>,
    /// The server host-key fingerprint observed during the handshake.
    host_key: Arc<std::sync::Mutex<Option<String>>>,
}

impl SshClient {
    /// Opens a TCP connection to `host:port` and authenticates.
    pub async fn connect(config: SshConfig) -> Result<Self> {
        let SshConfig {
            host,
            port,
            username,
            auth,
            expected_host_key,
        } = config;

        Self::establish(
            &username,
            auth,
            expected_host_key,
            None,
            || format!("connection to {host}:{port} timed out"),
            |verifier| client::connect(build_config(), (host.as_str(), port), verifier),
        )
        .await
    }

    /// The server host-key fingerprint (`SHA256:...`) observed during the
    /// handshake. Used to pin the key on first contact.
    pub fn host_key_fingerprint(&self) -> Option<String> {
        self.host_key.lock().ok().and_then(|guard| guard.clone())
    }

    /// Opens an SSH session over the stdio of a spawned proxy command instead of
    /// a direct TCP socket. The proxy (e.g. `cloudflared access ssh --hostname
    /// H`) bridges its stdin/stdout to the target's SSH port; russh speaks SSH
    /// over that duplex stream. The child is kept alive for the session and
    /// killed on drop.
    ///
    /// This is how the app reaches a server after the Cloudflare tunnel lockdown
    /// closes the public SSH port: the connector Unit routes the tunnel to the
    /// host sshd via `host.containers.internal:22` (returning over loopback,
    /// never firewalled), so SSH stays reachable through it.
    pub async fn connect_via(
        program: &Path,
        args: &[String],
        username: &str,
        auth: SshAuth,
        expected_host_key: Option<String>,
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

        Self::establish(
            username,
            auth,
            expected_host_key,
            Some(child),
            || "SSH proxy connection timed out".to_string(),
            |verifier| client::connect_stream(build_config(), stream, verifier),
        )
        .await
    }

    async fn establish<
        F: Future<Output = std::result::Result<Handle<HostKeyVerifier>, russh::Error>>,
    >(
        username: &str,
        auth: SshAuth,
        expected_host_key: Option<String>,
        transport: Option<tokio::process::Child>,
        timeout_message: impl FnOnce() -> String,
        connect: impl FnOnce(HostKeyVerifier) -> F,
    ) -> Result<Self> {
        let host_key = Arc::new(std::sync::Mutex::new(None));
        let verifier = HostKeyVerifier {
            expected: expected_host_key,
            captured: host_key.clone(),
        };

        // Bound the TCP connect + SSH handshake so an unreachable or half-open
        // host fails fast instead of hanging; the provisioning layer retries
        // around this while a freshly created VPS finishes booting.
        let mut handle = tokio::time::timeout(CONNECT_TIMEOUT, connect(verifier))
            .await
            .map_err(|_| InfraError::Ssh(timeout_message()))?
            .map_err(ssh_err)?;
        authenticate(&mut handle, username, auth).await?;
        Ok(Self {
            handle,
            transport,
            host_key,
        })
    }

    /// Runs `script` and buffers its full output.
    pub async fn exec(&self, script: &Script) -> Result<CommandOutput> {
        self.open_session()
            .await?
            .exec_with_stdin(script, &[])
            .await
    }

    /// Runs `script`, forwarding output chunks to `on_chunk` as they arrive,
    /// and returns the exit code.
    pub async fn exec_streaming<F>(&self, script: &Script, on_chunk: F) -> Result<i32>
    where
        F: FnMut(SshChunk),
    {
        self.open_session()
            .await?
            .exec_streaming_input(LAUNCHER, &[&frame(script)], on_chunk)
            .await
    }

    /// Runs `command` as the server receives it, with no launcher and nothing
    /// on its standard input. Tests use it for the commands that prepare or
    /// inspect a disposable server, and to speak to an account whose
    /// `authorized_keys` line forces its command: sshd hands that command the
    /// request as `SSH_ORIGINAL_COMMAND`, which no shell reads.
    #[cfg(test)]
    pub async fn exec_raw(&self, command: &str) -> Result<CommandOutput> {
        self.open_session()
            .await?
            .collect_output(command, &[])
            .await
    }

    /// Opens a session channel for one later command, so that a failure to open it is known
    /// before that command is sent.
    pub async fn open_session(&self) -> Result<SessionChannel> {
        let channel = self.handle.channel_open_session().await.map_err(ssh_err)?;
        Ok(SessionChannel { channel })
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

fn build_config() -> Arc<client::Config> {
    Arc::new(client::Config {
        keepalive_interval: Some(KEEPALIVE_INTERVAL),
        ..Default::default()
    })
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
        assert!(russh::keys::decode_secret_key(&keypair.private_openssh, None).is_ok());
    }

    #[test]
    fn public_key_from_private_recovers_the_generated_public_key() {
        let keypair = generate_ed25519_keypair().unwrap();
        let derived = public_key_from_private(&keypair.private_openssh).unwrap();
        // Deriving the public key from the private half must match the generated
        // public key exactly, so the bootstrap purge names the right old key.
        assert_eq!(derived, keypair.public_openssh);
    }
}

/// Transport tests against a real, in-process `russh` SSH server on loopback.
/// They exercise [`SshClient`] over an actual SSH connection, auth acceptance
/// and rejection, exec exit-code propagation, and SFTP uploads, without any
/// external host.
#[cfg(test)]
pub(crate) mod transport_tests;
