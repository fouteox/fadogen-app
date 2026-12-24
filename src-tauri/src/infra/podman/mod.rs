//! Podman boundary: the single port through which the application talks to
//! the Engine.
//!
//! Everything Fadogen does with Podman goes through [`PodmanPort`]: probing
//! the CLI, listing, creating and starting the Machine, and running commands
//! where the Engine lives, standard input included. `systemctl --user`,
//! `journalctl --user` and `podman exec` all ride that last path.
//!
//! Where the Engine lives depends on the platform, and [`Channel`] names the
//! two answers. On macOS it is the Machine, reached over `podman machine
//! ssh`. On Linux there is no Machine: rootless Podman and the user's systemd
//! are the host's own, and the same command runs through a local `sh -c`.
//! Both ends are a shell that re-splits the joined command, so a caller
//! quotes its words once, for either channel.
//!
//! [`cli::PodmanCli`] implements the port on the real CLI;
//! [`fake::ScriptedPodman`] replays scripted answers and records every call
//! so orchestration can be tested without a virtual machine.

pub mod cli;
#[cfg(test)]
pub mod fake;
#[cfg(unix)]
mod gvproxy;

use std::collections::BTreeMap;

use serde::Deserialize;
use thiserror::Error;

use crate::shared::shell::Script;

pub use cli::PodmanCli;

/// Name of the Machine Fadogen drives: Podman's default Machine, the one
/// `podman machine ssh` targets when no name is given (ADR 0003).
///
/// The Machine is identified by this name in `podman machine list`; the
/// `Default` field of that list marks the default *connection*, not the
/// Machine (Podman reports it false even for the only Machine on the host).
pub const DEFAULT_MACHINE_NAME: &str = "podman-machine-default";

/// How a command of the port reaches the Engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// `podman machine ssh <default> -- <command>`: podman joins the command
    /// with spaces and the Machine's shell re-splits it.
    Machine,
    /// `sh -c '<command joined with spaces>'` on the host itself: the local
    /// shell re-splits it the same way.
    Local,
}

impl Channel {
    /// The channel of the host running `os`, a value of
    /// `std::env::consts::OS`. Only Linux runs the Engine on the host.
    pub fn for_os(os: &str) -> Self {
        if os == "linux" {
            Self::Local
        } else {
            Self::Machine
        }
    }

    /// The program and arguments that carry `command` over this channel.
    fn invocation(self, command: &[&str]) -> (&'static str, Vec<String>) {
        match self {
            Self::Machine => (
                "podman",
                ["machine", "ssh", DEFAULT_MACHINE_NAME, "--"]
                    .iter()
                    .chain(command)
                    .map(ToString::to_string)
                    .collect(),
            ),
            Self::Local => ("sh", vec!["-c".to_string(), command.join(" ")]),
        }
    }
}

/// A Podman Machine as listed by `podman machine list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub name: String,
    pub running: bool,
    pub starting: bool,
}

/// What `wsl --status` says of a Windows host, read as Podman reads it
/// before it creates a Machine: `pkg/machine/wsl/wutil/wutil.go`, l. 90-108
/// at tag v5.4.0 and l. 17-23 and 54-122 at tag v6.0.2. A default version
/// of 1 and a disabled WSL 1 component both leave [`Self::Ready`]: Podman
/// imports its distribution with `--version 2` whatever the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WslStatus {
    /// Nothing in the output says a WSL 2 distribution cannot run.
    Ready,
    /// WSL is not installed, or `wsl --status` failed without a known text.
    NotInstalled,
    /// WSL is there without the kernel WSL 2 boots.
    KernelMissing,
    /// The Windows feature that runs the WSL 2 virtual machine is off.
    VirtualMachinePlatformDisabled,
}

impl WslStatus {
    /// The command the user runs to lift this status, `None` when nothing
    /// is to lift. Both ask for administrator rights, so the app names them
    /// and never runs them. They are the ones `wsl.exe` prints itself,
    /// `--no-distribution` sparing a distribution Podman has no use for.
    pub fn remedy(self) -> Option<&'static str> {
        match self {
            Self::Ready => None,
            Self::NotInstalled | Self::VirtualMachinePlatformDisabled => {
                Some("wsl --install --no-distribution")
            }
            Self::KernelMissing => Some("wsl --update"),
        }
    }
}

/// What the systemd of the user makes of a Quadlet file, on a host that runs
/// the Engine itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserSystemd {
    /// It answers, and finds the generator that turns the file into a service.
    Ready,
    /// It answers, and would load no service from the file: Podman installed
    /// its generator in no directory systemd reads, or the generator is
    /// masked there. The reload that follows a deposit succeeds all the same.
    NoQuadletGenerator,
}

/// Captured output of a command run over the port's [`Channel`].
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
/// command run over the channel (see [`CommandOutput`]).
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
    /// `wsl --status` gave no answer to read, which says nothing of WSL.
    #[error("`wsl --status` could not be read: {0}")]
    WslProbe(String),
    /// The systemd of the user gave no answer to read.
    #[error("{0}")]
    UserSystemdProbe(String),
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

    /// Stops the default Machine (`podman machine stop`). Only ever driven
    /// on a Machine that reads running and refuses every ssh, which nothing
    /// can use any more (issue #364).
    async fn stop_default_machine(&self) -> Result<()>;

    /// Whether the default Machine runs with user-mode networking, read in
    /// `podman machine inspect`. `None` on a host where the mode is not a
    /// choice, and nothing is run there: only a WSL Machine can exist
    /// without it, every other provider always relays through gvproxy.
    async fn default_machine_user_mode_networking(&self) -> Result<Option<bool>>;

    /// Whether the host can run a WSL 2 Machine, read in `wsl --status`.
    /// `None` on a host whose Machine is not a WSL distribution, and
    /// nothing is run there. No `podman` command that only reads tells a
    /// missing WSL: `--version` and `machine list` answer without it, and
    /// `machine init` of Podman 5.4 sets out to install it.
    async fn wsl_status(&self) -> Result<Option<WslStatus>>;

    /// Whether the systemd of the user can run a Quadlet file. `None` on a
    /// host whose Engine lives in a Machine, which Podman builds with both,
    /// and nothing is run there.
    async fn user_systemd(&self) -> Result<Option<UserSystemd>>;

    /// The channel [`Self::ssh`] runs its commands over. The domain reads it
    /// to pick what differs between the two ends, the Quadlet directory
    /// first.
    fn channel(&self) -> Channel;

    /// Runs `command` where the Engine lives, feeding it `stdin` when given.
    /// Over [`Channel::Machine`] that is the default Machine, through
    /// `podman machine ssh`. Over [`Channel::Local`] it is the host, through
    /// `sh -c`, and despite the method's name no ssh is involved. Either way
    /// `command` is joined with spaces and a shell re-splits it, so a word
    /// that must survive intact has to be shell-quoted by the caller.
    ///
    /// Standard input only ever carries a [`Script`]: its code is constant
    /// and its values are variables, so the port has no path that hands a
    /// shell text it would read as code. [`Self::run_script`] and
    /// [`Self::exec_script`] are the two shells that read one.
    async fn ssh(&self, command: &[&str], stdin: Option<&Script>) -> Result<CommandOutput>;

    /// `systemctl --user <args>` where the Engine lives, over [`Self::ssh`].
    async fn systemctl_user(&self, args: &[&str]) -> Result<CommandOutput> {
        let command = prefixed(&["systemctl", "--user"], args);
        self.ssh(&command, None).await
    }

    /// `journalctl --user <args>` where the Engine lives, over [`Self::ssh`].
    async fn journalctl_user(&self, args: &[&str]) -> Result<CommandOutput> {
        let command = prefixed(&["journalctl", "--user"], args);
        self.ssh(&command, None).await
    }

    /// Runs `script` by `sh` where the Engine lives, over [`Self::ssh`]: the
    /// script travels on standard input, so neither its values nor its
    /// length ever reach a command line.
    async fn run_script(&self, script: &Script) -> Result<CommandOutput> {
        self.ssh(&["sh"], Some(script)).await
    }

    /// Runs `script` by `sh -s` inside the running container `container`,
    /// through `podman exec -i`, over [`Self::ssh`]. The script travels on
    /// standard input, which keeps credentials and SQL out of every argv.
    /// `container` is a word of the joined command, quoted by the caller.
    async fn exec_script(&self, container: &str, script: &Script) -> Result<CommandOutput> {
        let argv = ["podman", "exec", "-i", container, "sh", "-s"];
        self.ssh(&argv, Some(script)).await
    }

    /// `podman exec <container> <command>` where the Engine lives, over
    /// [`Self::ssh`]: runs a command inside a running container without
    /// publishing anything out of its pod (ADR 0018). The channel's shell
    /// re-splits the joined argv, so any word that must survive intact has
    /// to be shell-quoted by the caller.
    async fn exec(&self, container: &str, command: &[&str]) -> Result<CommandOutput> {
        let argv = prefixed(&["podman", "exec", container], command);
        self.ssh(&argv, None).await
    }

    /// The driver options of the network `name` where the Engine lives,
    /// read by `podman network inspect` over [`Self::ssh`]: `None` when no
    /// such network exists, an empty map when it was created without any
    /// option.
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
