//! Podman boundary: the single port through which the application talks to
//! the Engine.
//!
//! Everything Fadogen does with Podman (probing the CLI, listing / creating /
//! starting the Machine, running commands inside the Machine over
//! `podman machine ssh` with standard input, driving `systemctl --user` and
//! reading `journalctl --user` through that same ssh path) goes through
//! [`PodmanPort`]. [`cli::PodmanCli`] implements it on the real CLI;
//! [`fake::ScriptedPodman`] replays scripted answers and records every call
//! so orchestration can be tested without a virtual machine.

pub mod cli;
#[cfg(test)]
pub mod fake;

use std::collections::BTreeMap;

use serde::Deserialize;
use thiserror::Error;

pub use cli::PodmanCli;

/// Name of the Machine Fadogen drives: Podman's default Machine, the one
/// `podman machine ssh` targets when no name is given (ADR 0003).
///
/// The Machine is identified by this name in `podman machine list`; the
/// `Default` field of that list marks the default *connection*, not the
/// Machine (Podman reports it false even for the only Machine on the host).
pub const DEFAULT_MACHINE_NAME: &str = "podman-machine-default";

/// A Podman Machine as listed by `podman machine list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub name: String,
    pub running: bool,
    pub starting: bool,
}

/// Captured output of a command run inside the Machine over ssh.
///
/// Non-zero exit codes are data, not errors: `systemctl --user is-active`
/// reports state through its exit code, so the caller decides what a given
/// code means.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandOutput {
    /// Exit code, `None` when the process was killed by a signal.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// Failures of the Podman boundary itself, as opposed to the outcome of a
/// command run inside the Machine (see [`CommandOutput`]).
#[derive(Debug, Error)]
pub enum PodmanError {
    /// The `podman` executable is not on the PATH.
    #[error("podman is not installed")]
    NotInstalled,
    /// `podman <command>` exited with a non-zero status.
    #[error("`podman {command}` failed{}: {stderr}", code.map(|c| format!(" with exit code {c}")).unwrap_or_default())]
    CommandFailed {
        command: String,
        code: Option<i32>,
        stderr: String,
    },
    /// `podman <command>` did not finish within the allotted time.
    #[error("`podman {command}` timed out")]
    Timeout { command: String },
    /// Podman answered with output the port cannot interpret.
    #[error("unexpected podman output: {0}")]
    UnexpectedOutput(String),
    #[error("podman I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, PodmanError>;

/// The Engine boundary. The domain only ever sees this trait.
pub trait PodmanPort: Send + Sync {
    /// Client version reported by `podman --version` (e.g. `6.0.2`), or
    /// `None` when the CLI is not installed.
    async fn client_version(&self) -> Result<Option<String>>;

    /// Machines known to Podman (`podman machine list`).
    async fn list_machines(&self) -> Result<Vec<Machine>>;

    /// Creates the default Machine with upstream defaults (`podman machine
    /// init`, no provider override, no volume option, rootless).
    async fn init_default_machine(&self) -> Result<()>;

    /// Starts the default Machine (`podman machine start`).
    async fn start_default_machine(&self) -> Result<()>;

    /// Runs `command` inside the default Machine through `podman machine
    /// ssh`, feeding `stdin` to it when given. `command` is the argument
    /// vector handed to podman, which joins it for the remote shell.
    async fn ssh(&self, command: &[&str], stdin: Option<&[u8]>) -> Result<CommandOutput>;

    /// `systemctl --user <args>` inside the default Machine, over [`Self::ssh`].
    async fn systemctl_user(&self, args: &[&str]) -> Result<CommandOutput> {
        let command = prefixed(&["systemctl", "--user"], args);
        self.ssh(&command, None).await
    }

    /// `journalctl --user <args>` inside the default Machine, over [`Self::ssh`].
    async fn journalctl_user(&self, args: &[&str]) -> Result<CommandOutput> {
        let command = prefixed(&["journalctl", "--user"], args);
        self.ssh(&command, None).await
    }

    /// `podman exec <container> <command>` inside the default Machine, over
    /// [`Self::ssh`]: runs a command inside a running container without
    /// publishing anything out of its pod (ADR 0018). Podman joins the argv
    /// and the remote shell re-splits it, so any word that must survive
    /// intact has to be shell-quoted by the caller.
    /// Executes with stdin, keeping credentials and SQL out of the SSH argv.
    async fn exec_with_input(
        &self,
        container: &str,
        command: &[&str],
        stdin: &[u8],
    ) -> Result<CommandOutput> {
        let argv = prefixed(&["podman", "exec", "-i", container], command);
        self.ssh(&argv, Some(stdin)).await
    }

    async fn exec(&self, container: &str, command: &[&str]) -> Result<CommandOutput> {
        let argv = prefixed(&["podman", "exec", container], command);
        self.ssh(&argv, None).await
    }

    /// The driver options of the network `name` inside the default Machine
    /// (`podman network inspect`, over [`Self::ssh`]), `None` when no such
    /// network exists. A network created without any option reads as an
    /// empty map.
    async fn network_options(&self, name: &str) -> Result<Option<BTreeMap<String, String>>> {
        let output = self
            .ssh(&["podman", "network", "inspect", name], None)
            .await?;
        if !output.success() {
            if output.stderr.contains(NETWORK_NOT_FOUND) {
                return Ok(None);
            }
            return Err(PodmanError::CommandFailed {
                command: format!("network inspect {name}"),
                code: output.code,
                stderr: output.stderr.trim().to_string(),
            });
        }
        parse_network_options(&output.stdout)
    }
}

/// How `podman network inspect` names a network that does not exist: the
/// text of libnetwork's `ErrNoSuchNetwork`, unchanged between the common
/// v0.62.0 of Podman 5.4 and the v0.68.1 of Podman 6.0.2.
const NETWORK_NOT_FOUND: &str = "network not found";

/// The one field read of libnetwork's `Network` type. Podman leaves the key
/// out when the map is empty.
#[derive(Deserialize)]
struct NetworkInspectEntry {
    #[serde(default)]
    options: BTreeMap<String, String>,
}

/// Parses the JSON array `podman network inspect <name>` prints on success.
fn parse_network_options(stdout: &str) -> Result<Option<BTreeMap<String, String>>> {
    let entries: Vec<NetworkInspectEntry> = serde_json::from_str(stdout)
        .map_err(|e| PodmanError::UnexpectedOutput(format!("{e}: {}", stdout.trim())))?;
    Ok(entries.into_iter().next().map(|entry| entry.options))
}

fn prefixed<'a>(prefix: &[&'a str], args: &[&'a str]) -> Vec<&'a str> {
    prefix.iter().chain(args).copied().collect()
}
