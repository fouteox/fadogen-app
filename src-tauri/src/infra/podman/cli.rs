//! [`PodmanPort`] on the real `podman` CLI found on the PATH.

use std::io::ErrorKind;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::{CommandOutput, DEFAULT_MACHINE_NAME, Machine, PodmanError, PodmanPort, Result};
use crate::infra::command::silent_async_cmd;

/// Upper bound for the cheap probes (`--version`, `machine list`). Long
/// operations (init, start, ssh) run unbounded: a Machine init downloads an
/// image and a unit start may pull one.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Default, Clone, Copy)]
pub struct PodmanCli;

impl PodmanCli {
    pub fn new() -> Self {
        Self
    }

    fn command(args: &[&str]) -> Command {
        let mut cmd = silent_async_cmd("podman");
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    /// Runs `podman <args>` to completion and returns its raw output, mapping
    /// a missing executable to [`PodmanError::NotInstalled`].
    async fn run(args: &[&str], timeout: Option<Duration>) -> Result<CommandOutput> {
        let output = Self::command(args).output();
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
    async fn run_checked(args: &[&str], timeout: Option<Duration>) -> Result<CommandOutput> {
        let output = Self::run(args, timeout).await?;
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
        match Self::run_checked(&["--version"], Some(PROBE_TIMEOUT)).await {
            Ok(output) => parse_version_line(&output.stdout).map(Some),
            Err(PodmanError::NotInstalled) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn list_machines(&self) -> Result<Vec<Machine>> {
        let output = Self::run_checked(
            &["machine", "list", "--format", "json"],
            Some(PROBE_TIMEOUT),
        )
        .await?;
        parse_machine_list(&output.stdout)
    }

    async fn init_default_machine(&self) -> Result<()> {
        Self::run_checked(&["machine", "init", DEFAULT_MACHINE_NAME], None).await?;
        Ok(())
    }

    async fn start_default_machine(&self) -> Result<()> {
        Self::run_checked(&["machine", "start", DEFAULT_MACHINE_NAME], None).await?;
        Ok(())
    }

    /// `podman machine ssh <default> -- <command>`.
    ///
    /// Podman joins `command` with spaces and the remote shell re-splits it,
    /// so a word that must survive intact has to be shell-quoted by the caller.
    async fn ssh(&self, command: &[&str], stdin: Option<&[u8]>) -> Result<CommandOutput> {
        let mut args = vec!["machine", "ssh", DEFAULT_MACHINE_NAME, "--"];
        args.extend_from_slice(command);

        let mut cmd = Self::command(&args);
        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd.spawn().map_err(spawn_error)?;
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

#[cfg(test)]
mod tests {
    use super::*;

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
