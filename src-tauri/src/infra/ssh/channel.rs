use super::{InfraError, LAUNCHER, Result, Script, frame, ssh_err};
use russh::{ChannelMsg, client};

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

/// A session channel from [`super::SshClient::open_session`], which runs one command.
pub struct SessionChannel {
    pub(super) channel: russh::Channel<client::Msg>,
}

impl SessionChannel {
    /// Runs `script`, then hands it `input` on its standard input, sent
    /// while the output drains and closed with EOF. The script reads `input`
    /// as its own standard input, after the launcher has read the script.
    pub async fn exec_with_stdin(self, script: &Script, input: &[u8]) -> Result<CommandOutput> {
        self.collect_output(LAUNCHER, &[&frame(script), input])
            .await
    }

    pub(super) async fn collect_output(
        self,
        command: &str,
        input: &[&[u8]],
    ) -> Result<CommandOutput> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let exit_code = self
            .exec_streaming_input(command, input, |chunk| match chunk {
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
    pub(super) async fn exec_streaming_input<F>(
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
