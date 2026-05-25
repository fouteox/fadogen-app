//! Runs a playbook on the target itself via `ansible-playbook -c local`.

use std::collections::BTreeMap;

use tokio_util::sync::CancellationToken;

use super::model::ProvisioningEvent;
use super::output::{LineAssembler, summarize_failures, task_label};
use super::shell_quote;
use crate::infra::error::{InfraError, Result};
use crate::infra::ssh::{SshChunk, SshClient};

/// Parameters for a single playbook run.
pub struct PlaybookRun<'a> {
    /// Remote directory the bundle was uploaded to (used as working directory).
    pub remote_root: &'a str,
    /// Playbook path relative to `remote_root`.
    pub playbook: &'a str,
    /// Extra variables passed via `-e` as a JSON object.
    pub extra_vars: &'a BTreeMap<String, String>,
    /// Ansible tags to restrict execution (empty = all tags).
    pub tags: &'a [String],
    /// Path (relative to `remote_root`) of a 0600 file holding the sudo/become
    /// password. Passed via `--become-password-file` so the secret never appears
    /// in argv. `None` when connected as root or with passwordless sudo.
    pub become_password_file: Option<&'a str>,
}

/// Runs the playbook, forwarding progress and log events as they arrive.
///
/// Returns an error summarizing the `PLAY RECAP` failures when the run exits
/// non-zero, or a cancellation error if `cancel` is triggered mid-run.
pub async fn run_playbook<F>(
    ssh: &SshClient,
    run: &PlaybookRun<'_>,
    cancel: &CancellationToken,
    mut on_event: F,
) -> Result<()>
where
    F: FnMut(ProvisioningEvent),
{
    let command = build_command(run)?;

    let mut assembler = LineAssembler::new();
    let mut transcript: Vec<String> = Vec::new();

    let exit_code = {
        let stream = ssh.exec_streaming(&command, |chunk| {
            let bytes = match chunk {
                SshChunk::Stdout(bytes) | SshChunk::Stderr(bytes) => bytes,
            };
            assembler.push(&bytes, |line| {
                transcript.push(line.to_string());
                if let Some(label) = task_label(line) {
                    on_event(ProvisioningEvent::Progress(label));
                }
                on_event(ProvisioningEvent::Log(line.to_string()));
            });
        });

        tokio::select! {
            result = stream => result?,
            () = cancel.cancelled() => {
                return Err(InfraError::Ssh("provisioning cancelled".to_string()));
            }
        }
    };

    assembler.flush(|line| {
        transcript.push(line.to_string());
        on_event(ProvisioningEvent::Log(line.to_string()));
    });

    if exit_code == 0 {
        return Ok(());
    }

    let lines: Vec<&str> = transcript.iter().map(String::as_str).collect();
    let detail = summarize_failures(&lines)
        .unwrap_or_else(|| format!("ansible-playbook exited with code {exit_code}"));
    Err(InfraError::Ssh(detail))
}

/// Builds the remote shell command for an on-target (local connection) run.
fn build_command(run: &PlaybookRun<'_>) -> Result<String> {
    let mut command = format!(
        "cd {} && PATH=\"$HOME/.local/bin:$PATH\" ansible-playbook -i 'localhost,' -c local {}",
        shell_quote(run.remote_root),
        shell_quote(run.playbook),
    );

    if !run.extra_vars.is_empty() {
        let json =
            serde_json::to_string(run.extra_vars).map_err(|e| InfraError::Ssh(e.to_string()))?;
        command.push_str(&format!(" -e {}", shell_quote(&json)));
    }

    if !run.tags.is_empty() {
        command.push_str(&format!(" --tags {}", shell_quote(&run.tags.join(","))));
    }

    if let Some(path) = run.become_password_file {
        command.push_str(&format!(" --become-password-file {}", shell_quote(path)));
    }

    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_with<'a>(
        extra_vars: &'a BTreeMap<String, String>,
        tags: &'a [String],
    ) -> PlaybookRun<'a> {
        PlaybookRun {
            remote_root: "/opt/spin/ansible",
            playbook: "playbooks/provision.yml",
            extra_vars,
            tags,
            become_password_file: None,
        }
    }

    #[test]
    fn build_command_uses_local_connection() {
        let command = build_command(&run_with(&BTreeMap::new(), &[])).unwrap();
        assert!(command.contains("cd '/opt/spin/ansible'"));
        assert!(command.contains("ansible-playbook -i 'localhost,' -c local"));
        assert!(command.contains("'playbooks/provision.yml'"));
        assert!(!command.contains(" -e "));
        assert!(!command.contains("--tags"));
    }

    #[test]
    fn build_command_serializes_extra_vars_as_json() {
        let mut vars = BTreeMap::new();
        vars.insert("fadogen_target_user".to_string(), "deploy".to_string());
        let command = build_command(&run_with(&vars, &[])).unwrap();
        assert!(command.contains(r#"-e '{"fadogen_target_user":"deploy"}'"#));
    }

    #[test]
    fn build_command_joins_tags() {
        let tags = vec!["firewall".to_string(), "close_ssh".to_string()];
        let command = build_command(&run_with(&BTreeMap::new(), &tags)).unwrap();
        assert!(command.contains("--tags 'firewall,close_ssh'"));
    }

    #[test]
    fn build_command_omits_become_file_by_default() {
        let command = build_command(&run_with(&BTreeMap::new(), &[])).unwrap();
        assert!(!command.contains("--become-password-file"));
    }

    #[test]
    fn build_command_passes_become_file_when_set() {
        let vars = BTreeMap::new();
        let run = PlaybookRun {
            remote_root: "/opt/spin/ansible",
            playbook: "playbooks/provision.yml",
            extra_vars: &vars,
            tags: &[],
            become_password_file: Some(".become-pass"),
        };
        let command = build_command(&run).unwrap();
        assert!(command.contains("--become-password-file '.become-pass'"));
    }
}
