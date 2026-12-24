use russh::keys::decode_secret_key;
use russh::keys::ssh_key::{self, PublicKey};
use russh::server::{self, Auth, Handler, Msg, Session};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{Handle, OpenFlags, Status, StatusCode};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;

use super::generate_ed25519_keypair;

/// Files written through the test server's SFTP subsystem, keyed by path.
pub(crate) type SftpFiles = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// Behavior of the in-process test server, shared across its connections.
#[derive(Clone, Default)]
pub(crate) struct Behavior {
    /// Password that authenticates; any other (or `None`) is rejected.
    pub(crate) accept_password: Option<String>,
    /// OpenSSH public key that authenticates (matched by SHA-256 fingerprint).
    pub(crate) accept_public_key: Option<String>,
    /// Bytes streamed to the channel in response to any exec request.
    pub(crate) exec_stdout: Vec<u8>,
    /// Exit status reported for any exec request.
    pub(crate) exec_exit_status: u32,
    pub(crate) exec_without_status: bool,
    /// When set, the exec is terminated by this signal instead of exiting
    /// with `exec_exit_status` (mirrors a remote process killed by a signal).
    pub(crate) exec_exit_signal: Option<russh::Sig>,
    /// In-memory filesystem backing the `sftp` subsystem.
    pub(crate) sftp_files: SftpFiles,
    /// When set, the server runs each exec for real, as a server whose
    /// login shell is `sh` would: `sh -c <command>`, fed the bytes the
    /// client sent once it sends EOF. The fields above that shape an
    /// answer are then ignored.
    pub(crate) run_locally: bool,
    /// The home of the account that logs in, where exec, with
    /// [`Behavior::run_locally`], and SFTP then start. Without one, exec runs
    /// in this process's own and SFTP keeps its files in memory.
    pub(crate) home: Option<PathBuf>,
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

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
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
                    home: self.behavior.home.clone(),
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
        let output = run_with_input(&command, &input, self.behavior.home.as_deref()).await;
        session.data(channel, output.stdout)?;
        session.extended_data(channel, 1, output.stderr)?;
        session.exit_status_request(channel, output.status.code().unwrap_or(255) as u32)?;
        session.eof(channel)?;
        session.close(channel)?;
        Ok(())
    }
}

/// Runs `command` as a login shell `sh` would, with `input` on its
/// standard input, from the account's `home` if it has one.
async fn run_with_input(command: &[u8], input: &[u8], home: Option<&Path>) -> std::process::Output {
    use tokio::io::AsyncWriteExt;
    let command = String::from_utf8(command.to_vec()).expect("a UTF-8 command");
    let mut shell = tokio::process::Command::new("sh");
    if let Some(home) = home {
        shell.current_dir(home).env("HOME", home);
    }
    let mut child = shell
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
/// at their offset, and the handle is the path itself. A file is written under
/// `home` as it closes.
struct MemoryFs {
    files: SftpFiles,
    home: Option<PathBuf>,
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

    async fn close(&mut self, id: u32, handle: String) -> Result<Status, Self::Error> {
        if let Some(home) = &self.home {
            let files = self.files.lock().expect("sftp files lock");
            let content = files.get(&handle).ok_or(StatusCode::NoSuchFile)?;
            std::fs::write(home.join(&handle), content).map_err(|_| StatusCode::Failure)?;
        }
        Ok(Self::ok(id))
    }
}

pub(crate) async fn start_server(behavior: Behavior) -> u16 {
    start_server_pinned_host(behavior).await.0
}

/// Give each server a single host identity across all connections.
pub(crate) async fn start_server_pinned_host(behavior: Behavior) -> (u16, String) {
    let host = generate_ed25519_keypair().expect("host key");
    let fingerprint = PublicKey::from_openssh(&host.public_openssh)
        .expect("parse host public key")
        .fingerprint(ssh_key::HashAlg::Sha256)
        .to_string();
    let key = decode_secret_key(&host.private_openssh, None).expect("parse host key");
    let config = Arc::new(server::Config {
        keys: vec![key],
        auth_rejection_time: Duration::from_millis(10),
        ..Default::default()
    });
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
            let config = config.clone();
            tokio::spawn(async move {
                if let Ok(session) = server::run_stream(config, socket, handler).await {
                    let _ = session.await;
                }
            });
        }
    });
    (port, fingerprint)
}
