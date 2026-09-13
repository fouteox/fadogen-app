//! Scripted fake of the Podman boundary for tests.
//!
//! A test scripts the answers each operation will give, in order, then runs
//! the orchestration under test and asserts on the recorded call sequence and
//! on the final state. An operation called without a scripted answer panics,
//! so a test cannot silently drift from the scenario it describes.

use std::collections::VecDeque;
use std::sync::Mutex;

use super::{CommandOutput, Machine, PodmanError, PodmanPort, Result};

/// One call made through the port, as recorded by [`ScriptedPodman`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PodmanCall {
    ClientVersion,
    ListMachines,
    InitDefaultMachine,
    StartDefaultMachine,
    Ssh {
        command: Vec<String>,
        stdin: Option<Vec<u8>>,
    },
}

impl PodmanCall {
    /// Shorthand for an ssh call without standard input.
    pub fn ssh(command: &[&str]) -> Self {
        Self::Ssh {
            command: command.iter().map(ToString::to_string).collect(),
            stdin: None,
        }
    }
}

#[derive(Default)]
pub struct ScriptedPodman {
    versions: Mutex<VecDeque<Result<Option<String>>>>,
    machine_lists: Mutex<VecDeque<Result<Vec<Machine>>>>,
    inits: Mutex<VecDeque<Result<()>>>,
    starts: Mutex<VecDeque<Result<()>>>,
    ssh_outputs: Mutex<VecDeque<Result<CommandOutput>>>,
    calls: Mutex<Vec<PodmanCall>>,
}

impl ScriptedPodman {
    pub fn new() -> Self {
        Self::default()
    }

    /// Scripts the next `client_version` answer.
    pub fn version(self, version: Option<&str>) -> Self {
        self.version_result(Ok(version.map(ToString::to_string)))
    }

    pub fn version_result(self, result: Result<Option<String>>) -> Self {
        self.versions.lock().unwrap().push_back(result);
        self
    }

    /// Scripts the next `list_machines` answer.
    pub fn machines(self, machines: Vec<Machine>) -> Self {
        self.machines_result(Ok(machines))
    }

    pub fn machines_result(self, result: Result<Vec<Machine>>) -> Self {
        self.machine_lists.lock().unwrap().push_back(result);
        self
    }

    /// Scripts the next `init_default_machine` answer.
    pub fn init_result(self, result: Result<()>) -> Self {
        self.inits.lock().unwrap().push_back(result);
        self
    }

    /// Scripts the next `start_default_machine` answer.
    pub fn start_result(self, result: Result<()>) -> Self {
        self.starts.lock().unwrap().push_back(result);
        self
    }

    /// Scripts the next `ssh` answer (also consumed by `systemctl_user` and
    /// `journalctl_user`, which go through ssh).
    pub fn ssh_output(self, output: CommandOutput) -> Self {
        self.ssh_result(Ok(output))
    }

    pub fn ssh_result(self, result: Result<CommandOutput>) -> Self {
        self.ssh_outputs.lock().unwrap().push_back(result);
        self
    }

    /// Every call made through the port so far, in order.
    pub fn calls(&self) -> Vec<PodmanCall> {
        self.calls.lock().unwrap().clone()
    }

    fn record(&self, call: PodmanCall) {
        self.calls.lock().unwrap().push(call);
    }

    fn next<T>(queue: &Mutex<VecDeque<Result<T>>>, operation: &str) -> Result<T> {
        queue
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("ScriptedPodman: unscripted call to `{operation}`"))
    }
}

impl PodmanPort for ScriptedPodman {
    async fn client_version(&self) -> Result<Option<String>> {
        self.record(PodmanCall::ClientVersion);
        Self::next(&self.versions, "client_version")
    }

    async fn list_machines(&self) -> Result<Vec<Machine>> {
        self.record(PodmanCall::ListMachines);
        Self::next(&self.machine_lists, "list_machines")
    }

    async fn init_default_machine(&self) -> Result<()> {
        self.record(PodmanCall::InitDefaultMachine);
        Self::next(&self.inits, "init_default_machine")
    }

    async fn start_default_machine(&self) -> Result<()> {
        self.record(PodmanCall::StartDefaultMachine);
        Self::next(&self.starts, "start_default_machine")
    }

    async fn ssh(&self, command: &[&str], stdin: Option<&[u8]>) -> Result<CommandOutput> {
        self.record(PodmanCall::Ssh {
            command: command.iter().map(ToString::to_string).collect(),
            stdin: stdin.map(<[u8]>::to_vec),
        });
        Self::next(&self.ssh_outputs, "ssh")
    }
}

/// Convenience for tests that script a boundary failure.
pub fn command_failed(command: &str, stderr: &str) -> PodmanError {
    PodmanError::CommandFailed {
        command: command.to_string(),
        code: Some(125),
        stderr: stderr.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(stdout: &str) -> CommandOutput {
        CommandOutput {
            code: Some(0),
            stdout: stdout.to_string(),
            stderr: String::new(),
        }
    }

    #[tokio::test]
    async fn replays_scripted_answers_in_order_and_records_calls() {
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(vec![Machine {
                name: "podman-machine-default".into(),
                running: false,
                starting: false,
            }])
            .init_result(Ok(()))
            .start_result(Ok(()))
            .ssh_output(ok("active\n"));

        assert_eq!(
            podman.client_version().await.unwrap().as_deref(),
            Some("6.0.2")
        );
        assert_eq!(podman.list_machines().await.unwrap().len(), 1);
        podman.init_default_machine().await.unwrap();
        podman.start_default_machine().await.unwrap();
        let out = podman.ssh(&["true"], Some(b"payload")).await.unwrap();
        assert_eq!(out.stdout, "active\n");

        assert_eq!(
            podman.calls(),
            vec![
                PodmanCall::ClientVersion,
                PodmanCall::ListMachines,
                PodmanCall::InitDefaultMachine,
                PodmanCall::StartDefaultMachine,
                PodmanCall::Ssh {
                    command: vec!["true".into()],
                    stdin: Some(b"payload".to_vec()),
                },
            ]
        );
    }

    #[tokio::test]
    async fn systemctl_and_journalctl_go_through_ssh() {
        let podman = ScriptedPodman::new()
            .ssh_output(ok("inactive\n"))
            .ssh_output(ok("log line\n"));

        podman
            .systemctl_user(&["is-active", "mailpit.service"])
            .await
            .unwrap();
        podman
            .journalctl_user(&["-u", "mailpit.service", "-n", "50"])
            .await
            .unwrap();

        assert_eq!(
            podman.calls(),
            vec![
                PodmanCall::ssh(&["systemctl", "--user", "is-active", "mailpit.service"]),
                PodmanCall::ssh(&["journalctl", "--user", "-u", "mailpit.service", "-n", "50"]),
            ]
        );
    }

    #[tokio::test]
    async fn exec_runs_inside_a_container_over_ssh() {
        // The exec capability is a default method built on ssh (ADR 0018):
        // the scripted double covers it with no code of its own, and the
        // exact remote argv is recorded.
        let podman = ScriptedPodman::new().ssh_output(ok(""));

        let out = podman
            .exec("fadogen-myapp-php", &["php", "artisan", "octane:reload"])
            .await
            .unwrap();
        assert!(out.success());

        assert_eq!(
            podman.calls(),
            vec![PodmanCall::ssh(&[
                "podman",
                "exec",
                "fadogen-myapp-php",
                "php",
                "artisan",
                "octane:reload",
            ])]
        );
    }

    #[tokio::test]
    #[should_panic(expected = "unscripted call to `list_machines`")]
    async fn unscripted_call_panics() {
        let podman = ScriptedPodman::new();
        let _ = podman.list_machines().await;
    }
}
