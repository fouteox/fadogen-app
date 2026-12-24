use super::*;

use crate::domain::units::model::{ContainerUnit, NetworkUnit, PinnedImage, PodUnit, SecretMount};
use crate::infra::podman::CommandOutput;
use crate::infra::podman::fake::{PodmanCall, ScriptedPodman, command_failed};

fn ok_output(stdout: &str) -> CommandOutput {
    CommandOutput {
        code: Some(0),
        stdout: stdout.to_string(),
        stderr: String::new(),
    }
}

/// The real local channel, confined to a scratch home: every command
/// first points `HOME` at it and sets or clears `XDG_CONFIG_HOME`, so
/// the shell that expands the Quadlet directory never sees the real
/// `~/.config`. The process environment itself is left alone.
struct ScratchHome {
    cli: crate::infra::podman::PodmanCli,
    home: std::path::PathBuf,
    xdg_config_home: Option<std::path::PathBuf>,
    /// A directory searched before the `PATH` of the process, where a
    /// test puts the fake `podman` it records calls with.
    tools: Option<std::path::PathBuf>,
}

impl ScratchHome {
    fn new(home: &Path, xdg_config_home: Option<&Path>) -> Self {
        Self {
            cli: crate::infra::podman::PodmanCli::for_os("linux"),
            home: home.to_path_buf(),
            xdg_config_home: xdg_config_home.map(Path::to_path_buf),
            tools: None,
        }
    }

    fn with_tools(mut self, tools: &Path) -> Self {
        self.tools = Some(tools.to_path_buf());
        self
    }
}

impl PodmanPort for ScratchHome {
    fn channel(&self) -> Channel {
        self.cli.channel()
    }
    async fn client_version(&self) -> podman::Result<Option<String>> {
        unreachable!()
    }
    async fn wsl_status(&self) -> podman::Result<Option<podman::WslStatus>> {
        unreachable!()
    }
    async fn user_systemd(&self) -> podman::Result<Option<podman::UserSystemd>> {
        unreachable!()
    }
    async fn default_machine_user_mode_networking(&self) -> podman::Result<Option<bool>> {
        unreachable!()
    }
    async fn list_machines(&self) -> podman::Result<Vec<podman::Machine>> {
        unreachable!()
    }
    async fn init_default_machine(&self) -> podman::Result<()> {
        unreachable!()
    }
    async fn start_default_machine(&self) -> podman::Result<()> {
        unreachable!()
    }
    async fn stop_default_machine(&self) -> podman::Result<()> {
        unreachable!()
    }
    async fn ssh(&self, command: &[&str], stdin: Option<&Script>) -> podman::Result<CommandOutput> {
        let quote = crate::shared::shell::shell_quote;
        let home = format!("HOME={}", quote(&self.home.to_string_lossy()));
        let xdg = match &self.xdg_config_home {
            Some(dir) => format!("export XDG_CONFIG_HOME={}", quote(&dir.to_string_lossy())),
            None => "unset XDG_CONFIG_HOME".to_string(),
        };
        let tools = match &self.tools {
            Some(dir) => format!("export PATH={}:\"$PATH\"", quote(&dir.to_string_lossy())),
            None => ":".to_string(),
        };
        let mut confined = vec!["export", &home, ";", &xdg, ";", &tools, ";"];
        confined.extend_from_slice(command);
        self.cli.ssh(&confined, stdin).await
    }
}

fn failed_output(stderr: &str) -> CommandOutput {
    CommandOutput {
        code: Some(1),
        stdout: String::new(),
        stderr: stderr.to_string(),
    }
}

fn container(name: &str) -> Unit {
    ContainerUnit::new(name, PinnedImage::new("docker.io/library/test", "1.0")).into()
}

fn test_units() -> Vec<Unit> {
    vec![NetworkUnit::new("fadogen").into(), container("standalone")]
}

/// The single ssh call a batched deposit sends: `sh` with the deposit
/// script on standard input, each file a pair of positional parameters
/// (issue #58).
fn batch_deposit_call(files: &[(&str, &str)]) -> PodmanCall {
    PodmanCall::Ssh {
        command: vec!["sh".to_string()],
        stdin: Some(deposit_script(Channel::Machine, files).unwrap().render()),
    }
}

/// A project's Units as removal receives them, in dependency order (the
/// pod before its members). Volumes are deliberately absent: they survive
/// the removal of their project (ADR 0017).
fn project_units() -> Vec<Unit> {
    let mut member =
        ContainerUnit::new("web-php", PinnedImage::new("docker.io/library/test", "1.0"));
    member.pod = Some("web".into());
    vec![PodUnit::new("web").into(), member.into()]
}

mod deposit;
mod failures;
mod local;
mod network;
mod observation;
mod pending;
mod removal;
mod secrets;
mod services;
mod standalone;
