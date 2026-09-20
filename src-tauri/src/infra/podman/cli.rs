//! [`PodmanPort`] on the real `podman` CLI found on the PATH.

use std::io::ErrorKind;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::{
    Channel, CommandOutput, DEFAULT_MACHINE_NAME, Machine, PodmanError, PodmanPort, Result,
};
use crate::infra::command::silent_async_cmd;

/// Upper bound for the cheap probes (`--version`, `machine list`). Long
/// operations (init, start, ssh) run unbounded: a Machine init downloads an
/// image and a unit start may pull one.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// The variable that makes `wsl.exe` print UTF-8 instead of UTF-16. Podman
/// decodes `wsl -l --quiet` as UTF-16: with the variable inherited it no
/// longer sees its own networking distribution, installs it a second time,
/// and `machine init` fails on `ERROR_ALREADY_EXISTS`.
const WSL_UTF8: &str = "WSL_UTF8";

#[derive(Debug, Clone, Copy)]
pub struct PodmanCli {
    channel: Channel,
    /// Whether the Machine is a WSL distribution, which only Windows runs.
    /// Windows shares [`Channel::Machine`] with macOS, so the channel cannot
    /// tell what differs there: how the Machine is created, the environment
    /// of every command, and whether its networking mode is a question.
    wsl: bool,
}

impl PodmanCli {
    /// The port of the host running `os`, a value of
    /// `std::env::consts::OS`: the one source of its channel and of what
    /// WSL changes.
    pub fn for_os(os: &str) -> Self {
        Self {
            channel: Channel::for_os(os),
            wsl: os == "windows",
        }
    }

    /// `program <args>` with captured output and no standard input.
    fn command<S: AsRef<std::ffi::OsStr>>(&self, program: &str, args: &[S]) -> Command {
        let mut cmd = silent_async_cmd(program);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if self.wsl {
            cmd.env_remove(WSL_UTF8);
        }
        cmd
    }

    /// `command` as [`PodmanPort::ssh`] carries it over the channel.
    fn channel_command(&self, command: &[&str]) -> Command {
        let (program, args) = self.channel.invocation(command);
        self.command(program, &args)
    }

    /// The arguments that create the default Machine. Under WSL the host
    /// gateway only exists with user-mode networking, and no address reaches
    /// the Windows loopback without it. Every other provider always runs
    /// that way and takes upstream defaults.
    fn init_args(&self) -> Vec<&'static str> {
        let mut args = vec!["machine", "init"];
        if self.wsl {
            args.push("--user-mode-networking");
        }
        args.push(DEFAULT_MACHINE_NAME);
        args
    }

    /// Runs `podman <args>` to completion and returns its raw output, mapping
    /// a missing executable to [`PodmanError::NotInstalled`].
    async fn run(&self, args: &[&str], timeout: Option<Duration>) -> Result<CommandOutput> {
        let output = self.command("podman", args).output();
        let output = match timeout {
            Some(limit) => {
                tokio::time::timeout(limit, output)
                    .await
                    .map_err(|_| PodmanError::Timeout {
                        command: args.join(" "),
                    })?
            }
            None => output.await,
        };
        Ok(output.map_err(spawn_error)?.into())
    }

    /// Like [`Self::run`] but turns a non-zero exit into
    /// [`PodmanError::CommandFailed`].
    async fn run_checked(&self, args: &[&str], timeout: Option<Duration>) -> Result<CommandOutput> {
        let output = self.run(args, timeout).await?;
        if output.success() {
            Ok(output)
        } else {
            Err(PodmanError::CommandFailed {
                command: args.join(" "),
                code: output.code,
                stderr: output.stderr.trim().to_string(),
            })
        }
    }
}

impl PodmanPort for PodmanCli {
    async fn client_version(&self) -> Result<Option<String>> {
        match self.run_checked(&["--version"], Some(PROBE_TIMEOUT)).await {
            Ok(output) => parse_version_line(&output.stdout).map(Some),
            Err(PodmanError::NotInstalled) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn list_machines(&self) -> Result<Vec<Machine>> {
        let output = self
            .run_checked(
                &["machine", "list", "--format", "json"],
                Some(PROBE_TIMEOUT),
            )
            .await?;
        parse_machine_list(&output.stdout)
    }

    async fn init_default_machine(&self) -> Result<()> {
        self.run_checked(&self.init_args(), None).await?;
        Ok(())
    }

    async fn start_default_machine(&self) -> Result<()> {
        self.run_checked(&["machine", "start", DEFAULT_MACHINE_NAME], None)
            .await?;
        Ok(())
    }

    async fn default_machine_user_mode_networking(&self) -> Result<Option<bool>> {
        if !self.wsl {
            return Ok(None);
        }
        let output = self
            .run_checked(
                &["machine", "inspect", DEFAULT_MACHINE_NAME],
                Some(PROBE_TIMEOUT),
            )
            .await?;
        parse_user_mode_networking(&output.stdout).map(Some)
    }

    fn channel(&self) -> Channel {
        self.channel
    }

    /// `podman machine ssh <default> -- <command>` over the Machine channel,
    /// `sh -c '<command>'` over the local one.
    ///
    /// Both join `command` with spaces for a shell that re-splits it, so a
    /// word that must survive intact has to be shell-quoted by the caller.
    async fn ssh(&self, command: &[&str], stdin: Option<&[u8]>) -> Result<CommandOutput> {
        let mut cmd = self.channel_command(command);
        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd.spawn().map_err(|e| match self.channel {
            Channel::Machine => spawn_error(e),
            // A missing `sh` says nothing about Podman.
            Channel::Local => PodmanError::Io(e),
        })?;
        if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
            pipe.write_all(bytes).await?;
            pipe.shutdown().await?;
        }
        Ok(child.wait_with_output().await?.into())
    }
}

/// A missing `podman` executable is a state the port reports, not an I/O error.
fn spawn_error(e: std::io::Error) -> PodmanError {
    match e.kind() {
        ErrorKind::NotFound => PodmanError::NotInstalled,
        _ => PodmanError::Io(e),
    }
}

impl From<std::process::Output> for CommandOutput {
    fn from(output: std::process::Output) -> Self {
        Self {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }
}

/// Extracts the version from `podman --version` (`podman version 6.0.2`).
fn parse_version_line(stdout: &str) -> Result<String> {
    stdout
        .split_whitespace()
        .last()
        .filter(|v| v.starts_with(|c: char| c.is_ascii_digit()))
        .map(ToString::to_string)
        .ok_or_else(|| PodmanError::UnexpectedOutput(stdout.trim().to_string()))
}

/// One entry of `podman machine list --format json`; only the fields the
/// port exposes are read.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MachineListEntry {
    name: String,
    running: bool,
    starting: bool,
}

/// Parses `podman machine list --format json`. Podman prints `[]` (or nothing
/// at all in some versions) when no Machine exists.
fn parse_machine_list(stdout: &str) -> Result<Vec<Machine>> {
    if stdout.trim().is_empty() {
        return Ok(Vec::new());
    }
    let entries: Option<Vec<MachineListEntry>> = serde_json::from_str(stdout)
        .map_err(|e| PodmanError::UnexpectedOutput(format!("{e}: {}", stdout.trim())))?;
    Ok(entries
        .unwrap_or_default()
        .into_iter()
        .map(|e| Machine {
            name: e.name,
            running: e.running,
            starting: e.starting,
        })
        .collect())
}

/// The one field read of `podman machine inspect`. No default: an entry
/// without it says nothing, and silence must not read as a mode.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MachineInspectEntry {
    user_mode_networking: bool,
}

/// Parses the JSON array `podman machine inspect <name>` prints on success,
/// one entry per named Machine.
fn parse_user_mode_networking(stdout: &str) -> Result<bool> {
    let unexpected = |detail: String| PodmanError::UnexpectedOutput(detail);
    let entries: Vec<MachineInspectEntry> =
        serde_json::from_str(stdout).map_err(|e| unexpected(format!("{e}: {}", stdout.trim())))?;
    entries
        .first()
        .map(|entry| entry.user_mode_networking)
        .ok_or_else(|| unexpected(stdout.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_channel_runs_the_command_through_a_local_shell() {
        let podman = PodmanCli::for_os("linux");
        let output = podman.ssh(&["echo", "hello"], None).await.unwrap();
        assert_eq!(output.code, Some(0));
        assert_eq!(output.stdout, "hello\n");
        assert_eq!(output.stderr, "");
    }

    #[tokio::test]
    async fn local_channel_keeps_a_shell_quoted_word_intact() {
        // The shell re-splits the joined command exactly as the Machine's
        // does: the quoted word survives with its inner spaces, the unquoted
        // ones are split and the operator is interpreted.
        let podman = PodmanCli::for_os("linux");
        let output = podman
            .ssh(
                &["printf", "'[%s]'", "'two  spaces'", "a", "b", "&&", "echo"],
                None,
            )
            .await
            .unwrap();
        assert_eq!(output.stdout, "[two  spaces][a][b]\n");
    }

    #[tokio::test]
    async fn local_channel_feeds_standard_input() {
        let podman = PodmanCli::for_os("linux");
        let output = podman
            .ssh(&["sh"], Some(b"echo from-stdin\n"))
            .await
            .unwrap();
        assert_eq!(output.stdout, "from-stdin\n");
    }

    #[tokio::test]
    async fn local_channel_returns_the_exit_code_and_stderr_as_data() {
        let podman = PodmanCli::for_os("linux");
        let output = podman
            .ssh(&["echo", "oops", ">&2", ";", "exit", "3"], None)
            .await
            .unwrap();
        assert_eq!(output.code, Some(3));
        assert_eq!(output.stdout, "");
        assert_eq!(output.stderr, "oops\n");
    }

    #[test]
    fn machine_channel_wraps_the_command_in_podman_machine_ssh() {
        let (program, args) =
            Channel::Machine.invocation(&["systemctl", "--user", "daemon-reload"]);
        assert_eq!(program, "podman");
        assert_eq!(
            args,
            [
                "machine",
                "ssh",
                DEFAULT_MACHINE_NAME,
                "--",
                "systemctl",
                "--user",
                "daemon-reload"
            ]
        );
    }

    #[test]
    fn local_channel_joins_the_command_for_sh() {
        let (program, args) = Channel::Local.invocation(&["rm", "-f", "'a b'"]);
        assert_eq!(program, "sh");
        assert_eq!(args, ["-c", "rm -f 'a b'"]);
    }

    #[test]
    fn only_linux_takes_the_local_channel() {
        assert_eq!(Channel::for_os("linux"), Channel::Local);
        assert_eq!(Channel::for_os("macos"), Channel::Machine);
        assert_eq!(Channel::for_os("windows"), Channel::Machine);
    }

    fn args_of(cmd: &Command) -> Vec<String> {
        cmd.as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn windows_creates_its_machine_with_user_mode_networking() {
        assert_eq!(
            PodmanCli::for_os("windows").init_args(),
            [
                "machine",
                "init",
                "--user-mode-networking",
                DEFAULT_MACHINE_NAME
            ]
        );
    }

    #[test]
    fn macos_creates_its_machine_with_upstream_defaults() {
        assert_eq!(
            PodmanCli::for_os("macos").init_args(),
            ["machine", "init", DEFAULT_MACHINE_NAME]
        );
    }

    #[test]
    fn the_os_picks_the_channel() {
        assert_eq!(PodmanCli::for_os("linux").channel(), Channel::Local);
        assert_eq!(PodmanCli::for_os("macos").channel(), Channel::Machine);
        assert_eq!(PodmanCli::for_os("windows").channel(), Channel::Machine);
    }

    #[test]
    fn windows_strips_wsl_utf8_from_every_command() {
        // Read off the built command, nothing is spawned. An explicit
        // removal shows as a key without a value.
        let cmd = PodmanCli::for_os("windows").command("podman", &["machine", "list"]);
        let removed: Vec<_> = cmd
            .as_std()
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(key, _)| key.to_string_lossy().into_owned())
            .collect();
        assert_eq!(removed, ["WSL_UTF8"]);
        assert_eq!(args_of(&cmd), ["machine", "list"]);
    }

    #[test]
    fn windows_strips_wsl_utf8_from_a_command_run_in_the_machine() {
        let cmd = PodmanCli::for_os("windows").channel_command(&["systemctl", "--user", "start"]);
        assert_eq!(cmd.as_std().get_program(), "podman");
        assert_eq!(args_of(&cmd)[..2], ["machine", "ssh"]);
        assert!(
            cmd.as_std()
                .get_envs()
                .any(|(key, value)| key == WSL_UTF8 && value.is_none())
        );
    }

    #[test]
    fn macos_and_linux_leave_the_environment_alone() {
        for os in ["macos", "linux"] {
            let cmd = PodmanCli::for_os(os).command("podman", &["--version"]);
            assert_eq!(cmd.as_std().get_envs().count(), 0, "{os}");
        }
    }

    #[test]
    fn parses_version_line() {
        assert_eq!(
            parse_version_line("podman version 6.0.2\n").unwrap(),
            "6.0.2"
        );
        assert_eq!(
            parse_version_line("podman version 6.1.0-dev").unwrap(),
            "6.1.0-dev"
        );
        assert!(matches!(
            parse_version_line("something else"),
            Err(PodmanError::UnexpectedOutput(_))
        ));
    }

    #[test]
    fn parses_machine_list_as_printed_by_podman_6() {
        // Captured from `podman machine list --format json` on Podman 6.0.2.
        let json = r#"[
    {
        "Name": "podman-machine-default",
        "Default": false,
        "Created": "2026-08-22T20:28:05.388753+02:00",
        "Running": true,
        "Starting": false,
        "LastUp": "2026-08-23T11:37:18.039236+02:00",
        "Stream": "default",
        "VMType": "libkrun",
        "CPUs": 7,
        "Memory": "2147483648",
        "Swap": "0",
        "DiskSize": "107374182400",
        "Port": 64692,
        "RemoteUsername": "core",
        "IdentityPath": "/Users/florian/.local/share/containers/podman/machine/machine",
        "UserModeNetworking": true
    }
]"#;
        let machines = parse_machine_list(json).unwrap();
        assert_eq!(
            machines,
            vec![Machine {
                name: "podman-machine-default".into(),
                running: true,
                starting: false,
            }]
        );
        assert_eq!(machines[0].name, DEFAULT_MACHINE_NAME);
    }

    #[test]
    fn parses_machine_list_as_shaped_by_podman_5_4() {
        // Written from the `ListReporter` of Podman 5.4.0, in
        // `pkg/domain/entities/machine.go` at tag v5.4.0, not captured on a
        // live 5.4: the 6.0.2 fields minus `Swap`, under applehv, the
        // default macOS provider of the 5.x line.
        let json = r#"[
    {
        "Name": "podman-machine-default",
        "Default": true,
        "Created": "2025-02-14T09:12:44.102345+01:00",
        "Running": false,
        "Starting": true,
        "LastUp": "2025-02-14T09:13:02.551203+01:00",
        "Stream": "default",
        "VMType": "applehv",
        "CPUs": 4,
        "Memory": "2147483648",
        "DiskSize": "107374182400",
        "Port": 51234,
        "RemoteUsername": "core",
        "IdentityPath": "/Users/florian/.local/share/containers/podman/machine/machine",
        "UserModeNetworking": true
    }
]"#;
        assert_eq!(
            parse_machine_list(json).unwrap(),
            vec![Machine {
                name: "podman-machine-default".into(),
                running: false,
                starting: true,
            }]
        );
    }

    /// The `podman machine inspect` array a run of the Windows bench
    /// printed under `== machine and engine`, cut out of its log as it is.
    fn inspect_of(log: &str) -> String {
        log.lines()
            .skip_while(|line| *line != "== machine and engine")
            .skip_while(|line| *line != "[")
            .scan(false, |closed, line| {
                if *closed {
                    return None;
                }
                *closed = line == "]";
                Some(line)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    const RUN4: &str =
        include_str!("../../../../docs/testing/windows-wsl-bench-runs/run4-35440308501.txt");
    const RUN5: &str =
        include_str!("../../../../docs/testing/windows-wsl-bench-runs/run5-35440312138.txt");

    #[test]
    fn reads_user_mode_networking_off_the_bench_inspect_outputs() {
        // Podman 6.1.2 under WSL: run 4 created its Machine with
        // `--user-mode-networking`, run 5 without.
        assert!(parse_user_mode_networking(&inspect_of(RUN4)).unwrap());
        assert!(!parse_user_mode_networking(&inspect_of(RUN5)).unwrap());
    }

    #[test]
    fn rejects_an_inspect_output_without_the_field_or_the_machine() {
        for stdout in ["[]", r#"[{"Name": "podman-machine-default"}]"#, "not json"] {
            assert!(
                matches!(
                    parse_user_mode_networking(stdout),
                    Err(PodmanError::UnexpectedOutput(_))
                ),
                "{stdout}"
            );
        }
    }

    #[tokio::test]
    async fn a_host_without_wsl_never_inspects_its_machine() {
        // Answered without a process: no `podman` has to be installed.
        for os in ["macos", "linux"] {
            let answer = PodmanCli::for_os(os)
                .default_machine_user_mode_networking()
                .await
                .unwrap();
            assert_eq!(answer, None, "{os}");
        }
    }

    #[test]
    fn parses_empty_machine_list() {
        assert!(parse_machine_list("[]\n").unwrap().is_empty());
        assert!(parse_machine_list("null\n").unwrap().is_empty());
        assert!(parse_machine_list("").unwrap().is_empty());
    }

    #[test]
    fn rejects_garbage_machine_list() {
        assert!(matches!(
            parse_machine_list("not json"),
            Err(PodmanError::UnexpectedOutput(_))
        ));
    }
}
