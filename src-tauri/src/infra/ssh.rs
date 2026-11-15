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

use russh::client::{self, Handle};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key, ssh_key};
use russh::{ChannelMsg, Disconnect};
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::OpenFlags;
use serde::Serialize;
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

/// The one command every [`Script`] asks the server to run.
///
/// The account's login shell reads it first, and that shell may be bash,
/// zsh, fish or another: the text holds no value, and neither `'` nor `\`,
/// the only characters any of them reads inside single quotes, so each
/// hands `/bin/sh` the same program. That program reads the script from
/// standard input, framed by [`frame`]: its length in bytes on one line,
/// which `read` takes byte by byte, then exactly that many bytes, which
/// `dd` takes one at a time so nothing past the script is consumed. Only
/// once the whole script is held does `eval` run it, so whatever follows
/// on standard input is the script's own, and a command it runs that reads
/// standard input never swallows the rest of the script.
const LAUNCHER: &str = "/bin/sh -c 'IFS= read -r fadogen_length && fadogen_script=$(dd bs=1 count=\"$fadogen_length\" 2>/dev/null) && [ -n \"$fadogen_script\" ] && eval \"$fadogen_script\"'";

/// What [`LAUNCHER`] reads ahead of the script's own input: the rendered
/// script inside one `{ }` group, preceded by the group's length. A
/// transfer cut short leaves the group open, a syntax error for `eval`, or
/// brings nothing, which the launcher refuses, so a partial script never
/// runs any of its lines and never passes for a success.
fn frame(script: &Script) -> Vec<u8> {
    let mut program = b"{\n".to_vec();
    program.extend_from_slice(&script.render());
    program.extend_from_slice(b"}\n");
    let mut framed = format!("{}\n", program.len()).into_bytes();
    framed.extend_from_slice(&program);
    framed
}

/// Runs `script` the way a server runs it: a login shell, `sh` here, reads
/// [`LAUNCHER`] as its command and gets the [`frame`] of `script`, then
/// `input`, on its standard input. `configure` sets the directory and the
/// environment the server would give it.
#[cfg(all(test, unix))]
pub(crate) fn run_like_a_server(
    script: &Script,
    input: &[u8],
    configure: impl FnOnce(&mut std::process::Command),
) -> std::process::Output {
    run_with_login_shell("sh", script, input, configure)
}

#[cfg(all(test, unix))]
fn run_with_login_shell(
    login_shell: &str,
    script: &Script,
    input: &[u8],
    configure: impl FnOnce(&mut std::process::Command),
) -> std::process::Output {
    use std::io::Write;
    let mut command = std::process::Command::new(login_shell);
    command
        .arg("-c")
        .arg(LAUNCHER)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure(&mut command);
    let mut child = command.spawn().expect("spawn the login shell");
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut bytes = frame(script);
    bytes.extend_from_slice(input);
    // Written from a thread, so that a script whose output fills its pipe
    // keeps draining. It may exit before it reads all of its input.
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&bytes);
    });
    let output = child.wait_with_output().expect("wait for the login shell");
    let _ = writer.join();
    output
}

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

/// Derives the `authorized_keys`-formatted public key (`ssh-ed25519 AAAA...`)
/// from an OpenSSH/PEM-encoded private key. Used by bootstrap-key rotation to
/// name the old root key to purge from the host's `authorized_keys`.
pub fn public_key_from_private(pem: &str) -> Result<String> {
    let key = decode_secret_key(pem, None).map_err(ssh_err)?;
    key.public_key().to_openssh().map_err(ssh_err)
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

        let host_key = Arc::new(std::sync::Mutex::new(None));
        let verifier = HostKeyVerifier {
            expected: expected_host_key,
            captured: host_key.clone(),
        };

        // Bound the TCP connect + SSH handshake so an unreachable or half-open
        // host fails fast instead of hanging; the provisioning layer retries
        // around this while a freshly created VPS finishes booting.
        let connect = client::connect(build_config(), (host.as_str(), port), verifier);
        let mut handle = tokio::time::timeout(CONNECT_TIMEOUT, connect)
            .await
            .map_err(|_| InfraError::Ssh(format!("connection to {host}:{port} timed out")))?
            .map_err(ssh_err)?;
        authenticate(&mut handle, &username, auth).await?;

        Ok(Self {
            handle,
            transport: None,
            host_key,
        })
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

        let host_key = Arc::new(std::sync::Mutex::new(None));
        let verifier = HostKeyVerifier {
            expected: expected_host_key,
            captured: host_key.clone(),
        };

        let connect = client::connect_stream(build_config(), stream, verifier);
        let mut handle = tokio::time::timeout(CONNECT_TIMEOUT, connect)
            .await
            .map_err(|_| InfraError::Ssh("SSH proxy connection timed out".to_string()))?
            .map_err(ssh_err)?;
        authenticate(&mut handle, username, auth).await?;

        Ok(Self {
            handle,
            transport: Some(child),
            host_key,
        })
    }

    /// Runs `script` and buffers its full output.
    pub async fn exec(&self, script: &Script) -> Result<CommandOutput> {
        self.open_session().await?.exec_buffered(script, &[]).await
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
        let session = self.open_session().await?;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let exit_code = session
            .exec_streaming_input(command, &[], |chunk| match chunk {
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

/// A session channel from [`SshClient::open_session`], which runs one command.
pub struct SessionChannel {
    channel: russh::Channel<client::Msg>,
}

impl SessionChannel {
    /// Runs `script`, then hands it `input` on its standard input, sent
    /// while the output drains and closed with EOF. The script reads `input`
    /// as its own standard input, after the launcher has read the script.
    pub async fn exec_with_stdin(self, script: &Script, input: &[u8]) -> Result<CommandOutput> {
        self.exec_buffered(script, input).await
    }

    async fn exec_buffered(self, script: &Script, input: &[u8]) -> Result<CommandOutput> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = self
            .exec_streaming_input(LAUNCHER, &[&frame(script), input], |chunk| match chunk {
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

    /// Runs `command`, sends the pieces of `input` in order on its standard
    /// input while the output drains, then closes it with EOF.
    async fn exec_streaming_input<F>(
        self,
        command: &str,
        input: &[&[u8]],
        mut on_chunk: F,
    ) -> Result<i32>
    where
        F: FnMut(SshChunk),
    {
        let channel = self.channel;
        channel.exec(true, command).await.map_err(ssh_err)?;
        let (mut reader, writer) = channel.split();
        let send = async {
            for piece in input {
                writer.data(*piece).await.map_err(ssh_err)?;
            }
            writer.eof().await.map_err(ssh_err)?;
            Ok::<_, InfraError>(())
        };
        let receive = async {
            let mut exit_code = None;
            let mut signal_code = None;
            // Loop until the channel fully closes; the exit status may arrive
            // before or after the final data, so we don't break early.
            while let Some(msg) = reader.wait().await {
                match msg {
                    ChannelMsg::Data { data } => on_chunk(SshChunk::Stdout(data.to_vec())),
                    ChannelMsg::ExtendedData { data, ext } if ext == SSH_EXTENDED_DATA_STDERR => {
                        on_chunk(SshChunk::Stderr(data.to_vec()));
                    }
                    ChannelMsg::ExitStatus { exit_status } => exit_code = Some(exit_status as i32),
                    // A process killed by a signal (OOM killer, operator kill, crash)
                    // carries no exit status. Map it to a non-zero code (128 + signal,
                    // the POSIX convention) so a signaled remote command, e.g. an
                    // interrupted ansible-playbook, is never mistaken for success.
                    ChannelMsg::ExitSignal { signal_name, .. } => {
                        signal_code = Some(signal_exit_code(&signal_name));
                    }
                    _ => {}
                }
            }

            // An explicit exit status wins; a signal otherwise means failure. A
            // channel that closes with neither leaves the remote outcome unknown.
            exit_code.or(signal_code).ok_or_else(|| {
                InfraError::Ssh("SSH channel closed without a remote exit status".into())
            })
        };
        let ((), status) = tokio::try_join!(send, receive)?;
        Ok(status)
    }
}

/// `SSH_EXTENDED_DATA_STDERR` data type code (RFC 4254 §5.2).
const SSH_EXTENDED_DATA_STDERR: u32 = 1;

/// Maps a remote exit signal to the conventional `128 + signal_number` exit code.
fn signal_exit_code(signal: &russh::Sig) -> i32 {
    use russh::Sig;
    let number = match signal {
        Sig::HUP => 1,
        Sig::INT => 2,
        Sig::QUIT => 3,
        Sig::ILL => 4,
        Sig::ABRT => 6,
        Sig::FPE => 8,
        Sig::KILL => 9,
        Sig::USR1 => 10,
        Sig::SEGV => 11,
        Sig::PIPE => 13,
        Sig::ALRM => 14,
        Sig::TERM => 15,
        Sig::Custom(_) => 0,
    };
    128 + number
}

fn build_config() -> Arc<client::Config> {
    Arc::new(client::Config {
        keepalive_interval: Some(KEEPALIVE_INTERVAL),
        ..Default::default()
    })
}

async fn authenticate(
    handle: &mut Handle<HostKeyVerifier>,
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
    handle: &mut Handle<HostKeyVerifier>,
    username: &str,
    public_key: String,
) -> Result<client::AuthResult> {
    let mut agent = AgentClient::connect_env().await.map_err(ssh_err)?;
    auth_via_agent(handle, username, public_key, &mut agent).await
}

#[cfg(windows)]
async fn authenticate_with_agent(
    handle: &mut Handle<HostKeyVerifier>,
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
    handle: &mut Handle<HostKeyVerifier>,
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
mod transport_tests {
    use super::{SshAuth, SshClient, SshConfig, generate_ed25519_keypair};
    use crate::shared::shell::Script;
    use russh::keys::decode_secret_key;
    use russh::keys::ssh_key::{self, PublicKey};
    use russh::server::{self, Auth, Handler, Msg, Session};
    use russh::{Channel, ChannelId};
    use russh_sftp::protocol::{Handle, OpenFlags, Status, StatusCode};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::net::TcpListener;

    /// Files written through the test server's SFTP subsystem, keyed by path.
    type SftpFiles = Arc<Mutex<HashMap<String, Vec<u8>>>>;

    /// Behavior of the in-process test server, shared across its connections.
    #[derive(Clone, Default)]
    struct Behavior {
        /// Password that authenticates; any other (or `None`) is rejected.
        accept_password: Option<String>,
        /// OpenSSH public key that authenticates (matched by SHA-256 fingerprint).
        accept_public_key: Option<String>,
        /// Bytes streamed to the channel in response to any exec request.
        exec_stdout: Vec<u8>,
        /// Exit status reported for any exec request.
        exec_exit_status: u32,
        exec_without_status: bool,
        /// When set, the exec is terminated by this signal instead of exiting
        /// with `exec_exit_status` (mirrors a remote process killed by a signal).
        exec_exit_signal: Option<russh::Sig>,
        /// In-memory filesystem backing the `sftp` subsystem.
        sftp_files: SftpFiles,
        /// When set, the server runs each exec for real, as a server whose
        /// login shell is `sh` would: `sh -c <command>`, fed the bytes the
        /// client sent once it sends EOF. The fields above that shape an
        /// answer are then ignored.
        run_locally: bool,
    }

    struct TestHandler {
        behavior: Arc<Behavior>,
        /// Session channels awaiting a subsystem request, which takes ownership
        /// of the channel stream.
        channels: HashMap<ChannelId, Channel<Msg>>,
        /// For [`Behavior::run_locally`], each exec's command and the input
        /// received so far.
        execs: HashMap<ChannelId, (Vec<u8>, Vec<u8>)>,
    }

    impl Handler for TestHandler {
        type Error = russh::Error;

        async fn auth_password(
            &mut self,
            _user: &str,
            password: &str,
        ) -> Result<Auth, Self::Error> {
            Ok(match &self.behavior.accept_password {
                Some(expected) if expected == password => Auth::Accept,
                _ => Auth::reject(),
            })
        }

        async fn auth_publickey(
            &mut self,
            _user: &str,
            key: server::VerifiedPublicKey<'_>,
        ) -> Result<Auth, Self::Error> {
            let authorized = self
                .behavior
                .accept_public_key
                .as_deref()
                .and_then(|pk| PublicKey::from_openssh(pk).ok())
                .is_some_and(|expected| {
                    expected.fingerprint(ssh_key::HashAlg::Sha256)
                        == key.public_key.fingerprint(ssh_key::HashAlg::Sha256)
                });
            Ok(if authorized {
                Auth::Accept
            } else {
                Auth::reject()
            })
        }

        async fn channel_open_session(
            &mut self,
            channel: Channel<Msg>,
            reply: server::ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            self.channels.insert(channel.id(), channel);
            reply.accept().await;
            Ok(())
        }

        async fn subsystem_request(
            &mut self,
            channel: ChannelId,
            name: &str,
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            match self.channels.remove(&channel) {
                Some(stream) if name == "sftp" => {
                    session.channel_success(channel)?;
                    let fs = MemoryFs {
                        files: self.behavior.sftp_files.clone(),
                    };
                    russh_sftp::server::run(stream.into_stream(), fs).await;
                }
                _ => session.channel_failure(channel)?,
            }
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: ChannelId,
            command: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            self.channels.remove(&channel);
            if self.behavior.run_locally {
                session.channel_success(channel)?;
                self.execs.insert(channel, (command.to_vec(), Vec::new()));
                return Ok(());
            }
            // Mirror a real sshd: acknowledge the (want-reply) exec, stream stdout,
            // report the exit status, then EOF + close so the client's wait loop
            // terminates.
            session.channel_success(channel)?;
            session.data(channel, self.behavior.exec_stdout.clone())?;
            if let Some(signal) = &self.behavior.exec_exit_signal {
                session.exit_signal_request(channel, signal.clone(), false, "killed", "")?;
            } else if !self.behavior.exec_without_status {
                session.exit_status_request(channel, self.behavior.exec_exit_status)?;
            }
            session.eof(channel)?;
            session.close(channel)?;
            Ok(())
        }

        async fn data(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            if let Some((_, input)) = self.execs.get_mut(&channel) {
                input.extend_from_slice(data);
            }
            Ok(())
        }

        async fn channel_eof(
            &mut self,
            channel: ChannelId,
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            let Some((command, input)) = self.execs.remove(&channel) else {
                return Ok(());
            };
            let output = run_with_input(&command, &input).await;
            session.data(channel, output.stdout)?;
            session.extended_data(channel, 1, output.stderr)?;
            session.exit_status_request(channel, output.status.code().unwrap_or(255) as u32)?;
            session.eof(channel)?;
            session.close(channel)?;
            Ok(())
        }
    }

    /// Runs `command` as a login shell `sh` would, with `input` on its
    /// standard input.
    async fn run_with_input(command: &[u8], input: &[u8]) -> std::process::Output {
        use tokio::io::AsyncWriteExt;
        let command = String::from_utf8(command.to_vec()).expect("a UTF-8 command");
        let mut child = tokio::process::Command::new("sh")
            .arg("-c")
            .arg(command)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn sh");
        let mut stdin = child.stdin.take().expect("piped stdin");
        let input = input.to_vec();
        let writer = tokio::spawn(async move {
            let _ = stdin.write_all(&input).await;
        });
        let output = child.wait_with_output().await.expect("wait for sh");
        let _ = writer.await;
        output
    }

    /// SFTP server backed by [`SftpFiles`]: open honors `TRUNCATE`, writes land
    /// at their offset, and the handle is the path itself.
    struct MemoryFs {
        files: SftpFiles,
    }

    impl MemoryFs {
        fn ok(id: u32) -> Status {
            Status {
                id,
                status_code: StatusCode::Ok,
                error_message: "Ok".to_string(),
                language_tag: "en-US".to_string(),
            }
        }
    }

    impl russh_sftp::server::Handler for MemoryFs {
        type Error = StatusCode;

        fn unimplemented(&self) -> Self::Error {
            StatusCode::OpUnsupported
        }

        async fn open(
            &mut self,
            id: u32,
            filename: String,
            pflags: OpenFlags,
            _attrs: russh_sftp::protocol::FileAttributes,
        ) -> Result<Handle, Self::Error> {
            let mut files = self.files.lock().expect("sftp files lock");
            let file = files.entry(filename.clone()).or_default();
            if pflags.contains(OpenFlags::TRUNCATE) {
                file.clear();
            }
            Ok(Handle {
                id,
                handle: filename,
            })
        }

        async fn write(
            &mut self,
            id: u32,
            handle: String,
            offset: u64,
            data: Vec<u8>,
        ) -> Result<Status, Self::Error> {
            let start = usize::try_from(offset).map_err(|_| StatusCode::Failure)?;
            let end = start + data.len();
            let mut files = self.files.lock().expect("sftp files lock");
            let file = files.get_mut(&handle).ok_or(StatusCode::NoSuchFile)?;
            if file.len() < end {
                file.resize(end, 0);
            }
            file[start..end].copy_from_slice(&data);
            Ok(Self::ok(id))
        }

        async fn close(&mut self, id: u32, _handle: String) -> Result<Status, Self::Error> {
            Ok(Self::ok(id))
        }
    }

    /// A fresh server config with a throwaway host key and near-instant auth
    /// rejection (so failure-path tests stay fast). The client uses a first-contact verifier,
    /// so a per-connection host key is fine.
    fn server_config() -> server::Config {
        let host = generate_ed25519_keypair().expect("generate host key");
        let key = decode_secret_key(&host.private_openssh, None).expect("parse host key");
        server::Config {
            keys: vec![key],
            auth_rejection_time: Duration::from_millis(10),
            ..Default::default()
        }
    }

    /// Starts the test server on an ephemeral loopback port and returns the port.
    /// Each accepted connection is driven to completion on its own task.
    async fn start_server(behavior: Behavior) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("local addr").port();
        let behavior = Arc::new(behavior);
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let handler = TestHandler {
                    behavior: behavior.clone(),
                    channels: HashMap::new(),
                    execs: HashMap::new(),
                };
                let config = Arc::new(server_config());
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, socket, handler).await {
                        let _ = session.await;
                    }
                });
            }
        });
        port
    }

    /// Fails the test rather than hang forever if a client operation never
    /// completes (e.g. a malformed server response stalling the wait loop).
    async fn within<T>(fut: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(10), fut)
            .await
            .expect("operation timed out")
    }

    fn password_config(port: u16, password: &str) -> SshConfig {
        SshConfig {
            host: "127.0.0.1".to_string(),
            port,
            username: "deploy".to_string(),
            auth: SshAuth::Password(password.to_string()),
            expected_host_key: None,
        }
    }

    fn key_config(port: u16, pem: &str) -> SshConfig {
        SshConfig {
            host: "127.0.0.1".to_string(),
            port,
            username: "admin".to_string(),
            auth: SshAuth::PrivateKey {
                pem: pem.to_string(),
                passphrase: None,
            },
            expected_host_key: None,
        }
    }

    /// Starts the test server with a fixed host key (so its fingerprint is stable
    /// across connections, unlike [`start_server`] which generates one per
    /// connection) and returns `(port, host_fingerprint)`.
    async fn start_server_pinned_host(behavior: Behavior) -> (u16, String) {
        let host = generate_ed25519_keypair().expect("host key");
        let fingerprint = PublicKey::from_openssh(&host.public_openssh)
            .expect("parse host public key")
            .fingerprint(ssh_key::HashAlg::Sha256)
            .to_string();

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("local addr").port();
        let behavior = Arc::new(behavior);
        let host_private = host.private_openssh.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let handler = TestHandler {
                    behavior: behavior.clone(),
                    channels: HashMap::new(),
                    execs: HashMap::new(),
                };
                let key = decode_secret_key(&host_private, None).expect("parse host key");
                let config = Arc::new(server::Config {
                    keys: vec![key],
                    auth_rejection_time: Duration::from_millis(10),
                    ..Default::default()
                });
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, socket, handler).await {
                        let _ = session.await;
                    }
                });
            }
        });
        (port, fingerprint)
    }

    fn tofu_config(port: u16, expected_host_key: Option<String>) -> SshConfig {
        SshConfig {
            host: "127.0.0.1".to_string(),
            port,
            username: "deploy".to_string(),
            auth: SshAuth::Password("pw".to_string()),
            expected_host_key,
        }
    }

    #[tokio::test]
    async fn connect_fails_when_nothing_is_listening() {
        // Bind then drop to obtain a port that refuses connections.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let result = within(SshClient::connect(password_config(port, "pw"))).await;
        assert!(result.is_err(), "connecting to a closed port must fail");
    }

    #[tokio::test]
    async fn password_auth_rejects_wrong_and_accepts_correct() {
        let port = start_server(Behavior {
            accept_password: Some("hunter2".to_string()),
            ..Default::default()
        })
        .await;

        let wrong = within(SshClient::connect(password_config(port, "wrong"))).await;
        assert!(wrong.is_err(), "a wrong password must be rejected");

        let ssh = within(SshClient::connect(password_config(port, "hunter2")))
            .await
            .expect("the correct password authenticates");
        within(ssh.disconnect()).await.expect("disconnect");
    }

    #[tokio::test]
    async fn publickey_auth_rejects_other_keys_and_accepts_the_authorized_one() {
        let authorized = generate_ed25519_keypair().unwrap();
        let other = generate_ed25519_keypair().unwrap();
        let port = start_server(Behavior {
            accept_public_key: Some(authorized.public_openssh.clone()),
            ..Default::default()
        })
        .await;

        let rejected = within(SshClient::connect(key_config(port, &other.private_openssh))).await;
        assert!(rejected.is_err(), "an unauthorized key must be rejected");

        let ssh = within(SshClient::connect(key_config(
            port,
            &authorized.private_openssh,
        )))
        .await
        .expect("the authorized key authenticates");
        within(ssh.disconnect()).await.expect("disconnect");
    }

    #[tokio::test]
    async fn exec_captures_stdout_and_zero_exit_code() {
        let port = start_server(Behavior {
            accept_password: Some("pw".to_string()),
            exec_stdout: b"deploy\n".to_vec(),
            exec_exit_status: 0,
            ..Default::default()
        })
        .await;

        let ssh = within(SshClient::connect(password_config(port, "pw")))
            .await
            .unwrap();
        let out = within(ssh.exec(&Script::from_code("id -un")))
            .await
            .expect("exec");
        assert_eq!(out.stdout, "deploy\n");
        assert_eq!(out.exit_code, 0);
        assert!(out.success());
        let _ = within(ssh.disconnect()).await;
    }

    #[tokio::test]
    async fn exec_propagates_a_nonzero_exit_code() {
        let port = start_server(Behavior {
            accept_password: Some("pw".to_string()),
            exec_exit_status: 7,
            ..Default::default()
        })
        .await;

        let ssh = within(SshClient::connect(password_config(port, "pw")))
            .await
            .unwrap();
        let out = within(ssh.exec(&Script::from_code("false")))
            .await
            .expect("exec");
        assert_eq!(out.exit_code, 7);
        assert!(
            !out.success(),
            "a non-zero exit code must not be reported as success"
        );
        let _ = within(ssh.disconnect()).await;
    }

    #[tokio::test]
    async fn a_session_opened_ahead_runs_its_command() {
        let port = start_server(Behavior {
            accept_password: Some("pw".to_string()),
            exec_stdout: b"deploy\n".to_vec(),
            exec_exit_status: 0,
            ..Default::default()
        })
        .await;

        let ssh = within(SshClient::connect(password_config(port, "pw")))
            .await
            .unwrap();
        let session = within(ssh.open_session()).await.expect("open");
        let out = within(session.exec_with_stdin(&Script::from_code("id -un"), b"input"))
            .await
            .expect("exec");
        assert_eq!(out.stdout, "deploy\n");
        assert!(out.success());
        let _ = within(ssh.disconnect()).await;
    }

    #[tokio::test]
    async fn exec_missing_exit_status_fails_closed() {
        let port = start_server(Behavior {
            accept_password: Some("pw".to_string()),
            exec_without_status: true,
            ..Default::default()
        })
        .await;
        let ssh = within(SshClient::connect(password_config(port, "pw")))
            .await
            .unwrap();
        assert!(
            within(ssh.exec(&Script::from_code("mutate")))
                .await
                .is_err()
        );
        let _ = within(ssh.disconnect()).await;
    }

    #[tokio::test]
    async fn exec_signaled_command_is_not_reported_as_success() {
        // A remote process killed by a signal (OOM killer, operator kill) sends an
        // exit-signal, not an exit-status. It must surface as a failure so a
        // half-finished ansible-playbook is never treated as a clean success.
        let port = start_server(Behavior {
            accept_password: Some("pw".to_string()),
            exec_exit_signal: Some(russh::Sig::KILL),
            ..Default::default()
        })
        .await;

        let ssh = within(SshClient::connect(password_config(port, "pw")))
            .await
            .unwrap();
        let out = within(ssh.exec(&Script::from_code("ansible-playbook site.yml")))
            .await
            .expect("exec");
        assert!(
            !out.success(),
            "a command killed by a signal must not be reported as success"
        );
        assert_eq!(out.exit_code, 137, "SIGKILL maps to 128 + 9");
        let _ = within(ssh.disconnect()).await;
    }

    /// A script crosses a real SSH channel to a server that runs it: its
    /// values arrive intact, then the input that follows it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_script_and_its_input_cross_the_channel_intact() {
        let port = start_server(Behavior {
            accept_password: Some("pw".to_string()),
            run_locally: true,
            ..Default::default()
        })
        .await;
        let ssh = within(SshClient::connect(password_config(port, "pw")))
            .await
            .unwrap();
        let mut script = Script::new();
        script.var("VALUE", "it's $(id) `id` \\ \n").unwrap();
        script.line("printf '[%s]' \"$VALUE\"; exit 3");
        let out = within(ssh.exec(&script)).await.expect("exec");
        assert_eq!(out.stdout, "[it's $(id) `id` \\ \n]");
        assert_eq!(out.exit_code, 3);

        let input = vec![b'x'; 300_000];
        let session = within(ssh.open_session()).await.unwrap();
        let out = within(session.exec_with_stdin(&Script::from_code("wc -c"), &input))
            .await
            .expect("exec");
        assert_eq!(out.stdout.trim(), "300000");

        let mut chunks = Vec::new();
        let code = within(
            ssh.exec_streaming(&Script::from_code("echo streamed"), |chunk| {
                chunks.push(chunk)
            }),
        )
        .await
        .expect("exec");
        assert_eq!(code, 0);
        assert!(chunks.iter().any(
            |chunk| matches!(chunk, super::SshChunk::Stdout(bytes) if bytes == b"streamed\n")
        ));
        let _ = within(ssh.disconnect()).await;
    }

    #[tokio::test]
    async fn host_key_tofu_captures_then_pins() {
        let (port, host_fp) = start_server_pinned_host(Behavior {
            accept_password: Some("pw".to_string()),
            ..Default::default()
        })
        .await;

        // First contact: accept any key and capture its fingerprint for pinning.
        let ssh = within(SshClient::connect(tofu_config(port, None)))
            .await
            .expect("first contact accepts the host key");
        assert_eq!(
            ssh.host_key_fingerprint().as_deref(),
            Some(host_fp.as_str())
        );
        within(ssh.disconnect()).await.expect("disconnect");

        // Pinned to the same key: accepted.
        let ssh = within(SshClient::connect(tofu_config(port, Some(host_fp.clone()))))
            .await
            .expect("the pinned host key is accepted");
        within(ssh.disconnect()).await.expect("disconnect");

        // Pinned to a different key: rejected, a changed host key is a possible MITM.
        let result = within(SshClient::connect(tofu_config(
            port,
            Some("SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string()),
        )))
        .await;
        assert!(
            result.is_err(),
            "a changed host key must be rejected (MITM protection)"
        );
    }

    #[tokio::test]
    async fn upload_writes_a_multi_packet_payload_intact() {
        let files = SftpFiles::default();
        let port = start_server(Behavior {
            accept_password: Some("pw".to_string()),
            sftp_files: files.clone(),
            ..Default::default()
        })
        .await;
        // Several times larger than an SFTP write packet, so the client splits
        // it into multiple writes that must land at their own offsets.
        let payload: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();

        let ssh = within(SshClient::connect(password_config(port, "pw")))
            .await
            .unwrap();
        within(ssh.upload("/opt/fadogen/bundle.tar", &payload))
            .await
            .expect("upload");
        within(ssh.disconnect()).await.expect("disconnect");

        let files = files.lock().unwrap();
        assert_eq!(
            files.get("/opt/fadogen/bundle.tar").map(Vec::len),
            Some(payload.len())
        );
        assert!(
            files["/opt/fadogen/bundle.tar"] == payload,
            "uploaded bytes must match"
        );
    }

    #[tokio::test]
    async fn upload_replaces_a_longer_existing_file() {
        let files = SftpFiles::default();
        let port = start_server(Behavior {
            accept_password: Some("pw".to_string()),
            sftp_files: files.clone(),
            ..Default::default()
        })
        .await;

        let ssh = within(SshClient::connect(password_config(port, "pw")))
            .await
            .unwrap();
        within(ssh.upload("/etc/fadogen/site.env", b"A=long-previous-value\n"))
            .await
            .expect("first upload");
        within(ssh.upload("/etc/fadogen/site.env", b"A=1\n"))
            .await
            .expect("second upload");
        within(ssh.disconnect()).await.expect("disconnect");

        assert_eq!(
            files
                .lock()
                .unwrap()
                .get("/etc/fadogen/site.env")
                .map(Vec::as_slice),
            Some(&b"A=1\n"[..]),
            "a shorter upload must not leave the previous tail behind"
        );
    }
}

/// What a server's shell does with [`LAUNCHER`] and a [`frame`]: run through
/// the login shells a server may have, cut short, or followed by input.
#[cfg(all(test, unix))]
mod launcher_tests {
    use super::{LAUNCHER, Script, frame, run_with_login_shell};

    /// Values a shell would read as code anywhere but inside a variable.
    const HOSTILE: &[&str] = &[
        "'",
        "\"",
        "$HOME",
        "`touch WITNESS`",
        "\\",
        "\\'",
        "line\nbreak",
        "$(touch WITNESS)",
        "; touch WITNESS",
        "",
        " spaced ",
        "*",
        "-n",
        "}",
        "{",
        "été 東京 🦀",
        "it's \"$(touch WITNESS)\" `touch WITNESS` ${HOME} \\'",
    ];

    /// The login shells installed here among those a server may give its
    /// accounts.
    fn login_shells() -> Vec<&'static str> {
        ["sh", "dash", "bash", "zsh", "fish", "ksh", "mksh"]
            .into_iter()
            .filter(|shell| {
                std::process::Command::new("sh")
                    .args(["-c", "command -v \"$1\" >/dev/null", "sh", shell])
                    .status()
                    .is_ok_and(|status| status.success())
            })
            .collect()
    }

    #[test]
    fn the_launcher_carries_no_character_a_login_shell_reads_in_single_quotes() {
        let quoted = LAUNCHER
            .strip_prefix("/bin/sh -c '")
            .and_then(|rest| rest.strip_suffix('\''))
            .expect("one single-quoted program");
        assert!(!quoted.contains('\''));
        assert!(!quoted.contains('\\'));
        assert!(!quoted.contains('\n'));
    }

    #[test]
    fn hostile_values_reach_the_script_intact_under_every_login_shell() {
        let shells = login_shells();
        assert!(shells.contains(&"sh"));
        for shell in shells {
            let cwd = tempfile::tempdir().unwrap();
            let mut script = Script::new();
            for value in HOSTILE {
                script.arg(value).unwrap();
            }
            script.var("VALUE", HOSTILE[HOSTILE.len() - 1]).unwrap();
            script.line("for value do printf '[%s]' \"$value\"; done");
            script.line("printf '<%s>' \"$VALUE\"");
            let output = run_with_login_shell(shell, &script, b"", |command| {
                command.current_dir(cwd.path());
            });
            assert!(
                output.status.success(),
                "{shell}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let expected: String = HOSTILE.iter().map(|value| format!("[{value}]")).collect();
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                format!("{expected}<{}>", HOSTILE[HOSTILE.len() - 1]),
                "{shell}"
            );
            assert!(!cwd.path().join("WITNESS").exists(), "{shell} ran a value");
        }
    }

    #[test]
    fn the_input_after_the_script_is_the_script_s_standard_input() {
        let input: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let output = run_with_login_shell("sh", &Script::from_code("exec cat"), &input, |_| {});
        assert!(output.status.success());
        assert_eq!(output.stdout, input);
    }

    #[test]
    fn a_command_that_reads_standard_input_never_swallows_the_script() {
        let output = run_with_login_shell("sh", &Script::from_code("cat\necho after"), b"", |_| {});
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "after\n");
    }

    #[test]
    fn the_exit_code_of_the_script_is_the_exit_code_of_the_command() {
        let output = run_with_login_shell("sh", &Script::from_code("exit 7"), b"", |_| {});
        assert_eq!(output.status.code(), Some(7));
    }

    /// A transfer cut anywhere before its end runs no line of the script.
    #[test]
    fn a_script_cut_short_runs_nothing() {
        use std::io::Write;
        let cwd = tempfile::tempdir().unwrap();
        let mut script = Script::new();
        script.var("VALUE", "{ } ; '").unwrap();
        script.line("touch WITNESS");
        script.line("show() { printf '%s' \"$VALUE\"; }");
        script.line("show");
        let framed = frame(&script);
        let header = framed.iter().position(|&byte| byte == b'\n').unwrap() + 1;
        for cut in header..framed.len() - 1 {
            let mut child = std::process::Command::new("sh")
                .arg("-c")
                .arg(LAUNCHER)
                .current_dir(cwd.path())
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(&framed[..cut]).unwrap();
            drop(stdin);
            assert!(!child.wait().unwrap().success(), "cut at {cut}");
            assert!(
                !cwd.path().join("WITNESS").exists(),
                "cut at {cut} ran a line"
            );
        }
    }
}
