//! Scripted fake of the Podman boundary for tests.
//!
//! A test scripts the answers each operation will give, in order, then runs
//! the orchestration under test and asserts on the recorded call sequence and
//! on the final state. An operation called without a scripted answer panics,
//! so a test cannot silently drift from the scenario it describes.

use std::collections::VecDeque;
use std::sync::Mutex;

use super::{
    Channel, CommandOutput, Machine, PodmanError, PodmanPort, Result, UserSystemd, WslStatus,
};
use crate::shared::shell::Script;

/// One call made through the port, as recorded by [`ScriptedPodman`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PodmanCall {
    ClientVersion,
    ListMachines,
    InitDefaultMachine,
    StartDefaultMachine,
    StopDefaultMachine,
    UserModeNetworking,
    WslStatus,
    UserSystemd,
    /// `stdin` is the script the call carried, as rendered.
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

    /// The script this call carried on standard input, as text.
    pub fn script(&self) -> Option<String> {
        match self {
            Self::Ssh {
                stdin: Some(stdin), ..
            } => Some(String::from_utf8(stdin.clone()).expect("a script is text")),
            _ => None,
        }
    }

    /// The value the script this call carried gives the variable `name`,
    /// read back from its head as the shell would.
    pub fn script_var(&self, name: &str) -> Option<String> {
        script_var(&self.script()?, name)
    }
}

/// The value `script`, a rendered [`Script`], gives the variable `name`:
/// its head is one `NAME='…'` assignment per variable, each embedded quote
/// written `'\''`.
pub fn script_var(script: &str, name: &str) -> Option<String> {
    let mut rest = script;
    while let Some((declared, quoted)) = rest.split_once("='") {
        if declared.is_empty()
            || !declared
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            return None;
        }
        let mut value = String::new();
        let mut tail = quoted;
        loop {
            let (part, after) = tail.split_once('\'')?;
            value.push_str(part);
            match after.strip_prefix("\\''") {
                Some(reopened) => {
                    value.push('\'');
                    tail = reopened;
                }
                None => {
                    tail = after;
                    break;
                }
            }
        }
        if declared == name {
            return Some(value);
        }
        rest = tail.strip_prefix('\n')?;
    }
    None
}

/// What a fake `podman` received when a script the port recorded ran under
/// a real `/bin/sh`: its arguments, word for word, and its standard input.
#[cfg(unix)]
#[derive(Debug)]
pub struct Replayed {
    pub args: Vec<String>,
    pub stdin: Vec<u8>,
}

/// Runs `script` by `/bin/sh` with a fake `podman` first on the `PATH`,
/// which records its arguments and standard input instead of running
/// anything, and returns what it received. The script must call it once.
#[cfg(unix)]
pub fn replay_podman(script: &str) -> Replayed {
    let dir = tempfile::tempdir().unwrap();
    crate::shared::test_exec::write_executable(
        &dir.path().join("podman"),
        "#!/bin/sh\nfor arg do printf '%s\\0' \"$arg\" >> \"$0.args\"; done\ncat > \"$0.stdin\"\n",
        0o755,
    );
    let path = std::env::join_paths(
        std::iter::once(dir.path().to_path_buf())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(script)
        .env("PATH", path)
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success(), "{script}");
    let args = std::fs::read_to_string(dir.path().join("podman.args")).unwrap();
    Replayed {
        args: args.split_terminator('\0').map(str::to_string).collect(),
        stdin: std::fs::read(dir.path().join("podman.stdin")).unwrap(),
    }
}

pub struct ScriptedPodman {
    channel: Channel,
    versions: Mutex<VecDeque<Result<Option<String>>>>,
    machine_lists: Mutex<VecDeque<Result<Vec<Machine>>>>,
    inits: Mutex<VecDeque<Result<()>>>,
    starts: Mutex<VecDeque<Result<()>>>,
    stops: Mutex<VecDeque<Result<()>>>,
    user_mode_networkings: Mutex<VecDeque<Result<Option<bool>>>>,
    wsl_statuses: Mutex<VecDeque<Result<Option<WslStatus>>>>,
    user_systemds: Mutex<VecDeque<Result<Option<UserSystemd>>>>,
    ssh_outputs: Mutex<VecDeque<Result<CommandOutput>>>,
    calls: Mutex<Vec<PodmanCall>>,
}

impl ScriptedPodman {
    /// A fake on the Machine channel, the one every macOS scenario runs on.
    pub fn new() -> Self {
        Self::on(Channel::Machine)
    }

    /// A fake on `channel`, for the scenarios the channel changes.
    pub fn on(channel: Channel) -> Self {
        Self {
            channel,
            versions: Mutex::default(),
            machine_lists: Mutex::default(),
            inits: Mutex::default(),
            starts: Mutex::default(),
            stops: Mutex::default(),
            user_mode_networkings: Mutex::default(),
            wsl_statuses: Mutex::default(),
            user_systemds: Mutex::default(),
            ssh_outputs: Mutex::default(),
            calls: Mutex::default(),
        }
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

    /// Scripts the next `stop_default_machine` answer.
    pub fn stop_result(self, result: Result<()>) -> Self {
        self.stops.lock().unwrap().push_back(result);
        self
    }

    /// Scripts the next `default_machine_user_mode_networking` answer.
    pub fn user_mode_networking(self, result: Result<Option<bool>>) -> Self {
        self.user_mode_networkings.lock().unwrap().push_back(result);
        self
    }

    /// Scripts the next `wsl_status` answer.
    pub fn wsl_status(self, result: Result<Option<WslStatus>>) -> Self {
        self.wsl_statuses.lock().unwrap().push_back(result);
        self
    }

    /// Scripts the next `user_systemd` answer.
    pub fn user_systemd(self, result: Result<Option<UserSystemd>>) -> Self {
        self.user_systemds.lock().unwrap().push_back(result);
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

    async fn stop_default_machine(&self) -> Result<()> {
        self.record(PodmanCall::StopDefaultMachine);
        Self::next(&self.stops, "stop_default_machine")
    }

    async fn default_machine_user_mode_networking(&self) -> Result<Option<bool>> {
        self.record(PodmanCall::UserModeNetworking);
        Self::next(
            &self.user_mode_networkings,
            "default_machine_user_mode_networking",
        )
    }

    async fn wsl_status(&self) -> Result<Option<WslStatus>> {
        self.record(PodmanCall::WslStatus);
        Self::next(&self.wsl_statuses, "wsl_status")
    }

    async fn user_systemd(&self) -> Result<Option<UserSystemd>> {
        self.record(PodmanCall::UserSystemd);
        Self::next(&self.user_systemds, "user_systemd")
    }

    fn channel(&self) -> Channel {
        self.channel
    }

    async fn ssh(&self, command: &[&str], stdin: Option<&Script>) -> Result<CommandOutput> {
        self.record(PodmanCall::Ssh {
            command: command.iter().map(ToString::to_string).collect(),
            stdin: stdin.map(Script::render),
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
    use std::collections::BTreeMap;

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
        let mut script = Script::new();
        script.line("payload");
        let out = podman.run_script(&script).await.unwrap();
        assert_eq!(out.stdout, "active\n");

        assert_eq!(
            podman.calls(),
            vec![
                PodmanCall::ClientVersion,
                PodmanCall::ListMachines,
                PodmanCall::InitDefaultMachine,
                PodmanCall::StartDefaultMachine,
                PodmanCall::Ssh {
                    command: vec!["sh".into()],
                    stdin: Some(b"payload\n".to_vec()),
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

    /// `podman network inspect fadogen` as Podman 6.0.2 printed it for a
    /// network created without any option: the `options` key is left out.
    const INSPECT_WITHOUT_OPTIONS: &str = r#"[
     {
          "name": "fadogen",
          "id": "0811125ac938b8a27cbf14dfbb602712c6191a1a4cf380bcda77daee9a1f2ada",
          "driver": "bridge",
          "network_interface": "podman1",
          "created": "2026-09-16T12:58:18.782870608Z",
          "subnets": [
               {
                    "subnet": "10.89.0.0/24",
                    "gateway": "10.89.0.1"
               }
          ],
          "ipv6_enabled": false,
          "internal": false,
          "dns_enabled": true,
          "ipam_options": {
               "driver": "host-local"
          },
          "containers": {}
     }
]"#;

    #[tokio::test]
    async fn network_options_reads_a_network_created_without_any() {
        let podman = ScriptedPodman::new().ssh_output(ok(INSPECT_WITHOUT_OPTIONS));

        let options = podman.network_options("fadogen").await.unwrap();

        assert_eq!(options, Some(BTreeMap::new()));
        assert_eq!(
            podman.calls(),
            vec![PodmanCall::ssh(&[
                "podman", "network", "inspect", "fadogen"
            ])]
        );
    }

    #[tokio::test]
    async fn network_options_reads_the_options_map() {
        // The `options` field of libnetwork's `Network` type, a string map
        // under the same key in common v0.62.0 (Podman 5.4) and v0.68.1
        // (Podman 6.0.2).
        let json = r#"[{"name": "fadogen", "driver": "bridge",
            "options": {"isolate": "strict", "mtu": "1400"}}]"#;
        let podman = ScriptedPodman::new().ssh_output(ok(json));

        let options = podman.network_options("fadogen").await.unwrap();

        assert_eq!(
            options,
            Some(BTreeMap::from([
                ("isolate".to_string(), "strict".to_string()),
                ("mtu".to_string(), "1400".to_string()),
            ]))
        );
    }

    #[tokio::test]
    async fn network_options_reads_an_absent_network_as_none() {
        // Measured on Podman 6.0.2: `[]` on stdout, the error on stderr,
        // exit code 125.
        let podman = ScriptedPodman::new().ssh_output(CommandOutput {
            code: Some(125),
            stdout: "[]\n".into(),
            stderr: "Error: network fadogen: network not found\n".into(),
        });

        assert_eq!(podman.network_options("fadogen").await.unwrap(), None);
    }

    #[tokio::test]
    async fn network_options_surfaces_any_other_failure() {
        let podman = ScriptedPodman::new().ssh_output(CommandOutput {
            code: Some(125),
            stdout: "[]\n".into(),
            stderr: "Error: cannot connect to Podman socket\n".into(),
        });

        assert!(matches!(
            podman.network_options("fadogen").await,
            Err(PodmanError::CommandFailed {
                code: Some(125),
                ..
            })
        ));
    }

    #[tokio::test]
    async fn network_options_rejects_unreadable_output() {
        let podman = ScriptedPodman::new().ssh_output(ok("not json"));

        assert!(matches!(
            podman.network_options("fadogen").await,
            Err(PodmanError::UnexpectedOutput(_))
        ));
    }

    #[tokio::test]
    #[should_panic(expected = "unscripted call to `list_machines`")]
    async fn unscripted_call_panics() {
        let podman = ScriptedPodman::new();
        let _ = podman.list_machines().await;
    }
}
