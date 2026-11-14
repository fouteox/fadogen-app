//! Runs a playbook on the target itself via `ansible-playbook -c local`.

use std::collections::BTreeMap;

use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::model::ProvisioningEvent;
use super::output::{LineAssembler, summarize_failures, task_label};
use crate::infra::error::{InfraError, Result};
use crate::infra::ssh::{SshChunk, SshClient};
use crate::shared::shell::shell_quote;

/// Parameters for a single playbook run.
pub struct PlaybookRun<'a> {
    /// Remote directory the bundle was uploaded to (used as working directory).
    pub remote_root: &'a str,
    /// Playbook path relative to `remote_root`.
    pub playbook: &'a str,
    /// Extra variables passed via `-e @file` as a JSON object.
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
/// non-zero, or a cancellation error if `cancel` is triggered mid-run. On
/// cancel the remote run is actively terminated, dropping the SSH channel does
/// not kill a non-PTY remote process, so it would otherwise keep running.
pub async fn run_playbook<F>(
    ssh: &SshClient,
    run: &PlaybookRun<'_>,
    cancel: &CancellationToken,
    mut on_event: F,
) -> Result<()>
where
    F: FnMut(ProvisioningEvent),
{
    // Per-run id, embedded on argv as a no-op ansible var so that, on cancel, we
    // can pkill exactly this run on the target.
    let run_id = Uuid::new_v4().to_string();

    // Stage the variables to a 0600 file and reference them with `-e @file`,
    // keeping any secret variable out of the remote argv.
    let vars_file = stage_extra_vars(ssh, run, &run_id).await?;

    let command = build_command(run, vars_file.as_deref(), &run_id)?;

    let mut assembler = LineAssembler::new();
    let mut transcript: Vec<String> = Vec::new();

    let outcome = {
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
            result = stream => Some(result),
            () = cancel.cancelled() => {
                // Actively terminate the remote run; dropping the channel doesn't.
                let _ = ssh.exec(&cancel_kill_command(&run_id)).await;
                None
            }
        }
    };

    // Best-effort cleanup of the staged vars file, whatever the outcome.
    if let Some(path) = &vars_file {
        let _ = ssh.exec(&format!("rm -f {}", shell_quote(path))).await;
    }

    let exit_code = match outcome {
        Some(result) => result?,
        None => return Err(InfraError::Ssh("provisioning cancelled".to_string())),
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

/// Writes the run's extra-vars to a 0600 JSON file on the target and returns its
/// absolute path, or `None` when there are no variables. The file is referenced
/// via `-e @file` so secrets in the variables never reach the remote argv. The
/// name is per-run (like the cancel marker) so interleaved runs never collide.
async fn stage_extra_vars(
    ssh: &SshClient,
    run: &PlaybookRun<'_>,
    run_id: &str,
) -> Result<Option<String>> {
    if run.extra_vars.is_empty() {
        return Ok(None);
    }
    let json = serde_json::to_string(run.extra_vars).map_err(|e| InfraError::Ssh(e.to_string()))?;
    let path = format!("{}/.fadogen-extra-vars-{run_id}.json", run.remote_root);
    ssh.upload(&path, json.as_bytes()).await?;
    let chmod = ssh
        .exec(&format!("chmod 600 {}", shell_quote(&path)))
        .await?;
    if !chmod.success() {
        // Don't leave a secret-bearing file behind at default perms on failure.
        let _ = ssh.exec(&format!("rm -f {}", shell_quote(&path))).await;
        return Err(InfraError::Ssh(format!(
            "failed to secure extra-vars file (exit {})",
            chmod.exit_code
        )));
    }
    Ok(Some(path))
}

/// Builds the remote shell command for an on-target (local connection) run.
pub(super) fn build_command(
    run: &PlaybookRun<'_>,
    vars_file: Option<&str>,
    run_id: &str,
) -> Result<String> {
    let mut command = format!(
        "cd {} && PATH=\"$HOME/.local/bin:$PATH\" ansible-playbook -i 'localhost,' -c local {}",
        shell_quote(run.remote_root),
        shell_quote(run.playbook),
    );

    if let Some(path) = vars_file {
        // The command runs after `cd {remote_root}` and the vars file is staged
        // directly under it, so reference it by name. Passing the full
        // `{remote_root}/...` path here would re-resolve against the changed
        // working directory and double the prefix.
        let name = path.rsplit('/').next().unwrap_or(path);
        command.push_str(&format!(" -e @{}", shell_quote(name)));
    }

    // Per-run marker (a no-op ansible var) present in argv so cancellation can
    // target exactly this run with `pkill -f`.
    command.push_str(&format!(" -e {}", shell_quote(&run_marker(run_id))));

    if !run.tags.is_empty() {
        command.push_str(&format!(" --tags {}", shell_quote(&run.tags.join(","))));
    }

    if let Some(path) = run.become_password_file {
        command.push_str(&format!(" --become-password-file {}", shell_quote(path)));
    }

    Ok(command)
}

/// The no-op ansible variable carrying the per-run id, present in the remote argv.
fn run_marker(run_id: &str) -> String {
    format!("fadogen_run_id={run_id}")
}

/// Builds the remote command that terminates a cancelled run, matched by its
/// argv marker.
fn cancel_kill_command(run_id: &str) -> String {
    let marker = run_marker(run_id);
    // Bracket the first character so this `pkill` invocation's own argv (which
    // contains the pattern) does not match it and terminate itself: `[f]adogen...`
    // matches the literal `fadogen...` in the run's argv but not the bracketed form.
    let pattern = format!("[{}]{}", &marker[..1], &marker[1..]);
    format!("pkill -TERM -f {}", shell_quote(&pattern))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_with<'a>(
        extra_vars: &'a BTreeMap<String, String>,
        tags: &'a [String],
    ) -> PlaybookRun<'a> {
        PlaybookRun {
            remote_root: "/opt/fadogen/ansible",
            playbook: "playbooks/provision.yml",
            extra_vars,
            tags,
            become_password_file: None,
        }
    }

    #[test]
    fn build_command_uses_local_connection() {
        let command = build_command(&run_with(&BTreeMap::new(), &[]), None, "rid").unwrap();
        assert!(command.contains("cd '/opt/fadogen/ansible'"));
        assert!(command.contains("ansible-playbook -i 'localhost,' -c local"));
        assert!(command.contains("'playbooks/provision.yml'"));
        assert!(!command.contains("-e @"));
        assert!(!command.contains("--tags"));
    }

    #[test]
    fn build_command_references_extra_vars_file_not_argv() {
        // Variables (which may carry secrets) must be referenced from the staged
        // file, never serialized onto the argv. The file lives in `remote_root`
        // (the run's cwd after `cd`), so it is referenced by name, a path that
        // repeats `remote_root` would re-resolve against the cwd and double the
        // prefix.
        let command = build_command(
            &run_with(&BTreeMap::new(), &[]),
            Some("/opt/fadogen/ansible/.fadogen-extra-vars.json"),
            "rid",
        )
        .unwrap();
        assert!(command.contains("-e @'.fadogen-extra-vars.json'"));
        assert!(
            !command.contains("-e @'/opt/fadogen/ansible/.fadogen-extra-vars.json'"),
            "must reference the vars file by name, not by a remote_root-prefixed path"
        );
    }

    #[test]
    fn build_command_embeds_cancel_marker() {
        let command = build_command(&run_with(&BTreeMap::new(), &[]), None, "abc123").unwrap();
        assert!(command.contains("-e 'fadogen_run_id=abc123'"));
    }

    #[test]
    fn build_command_joins_tags() {
        let tags = vec!["firewall".to_string(), "close_ssh".to_string()];
        let command = build_command(&run_with(&BTreeMap::new(), &tags), None, "rid").unwrap();
        assert!(command.contains("--tags 'firewall,close_ssh'"));
    }

    #[test]
    fn build_command_omits_become_file_by_default() {
        let command = build_command(&run_with(&BTreeMap::new(), &[]), None, "rid").unwrap();
        assert!(!command.contains("--become-password-file"));
    }

    #[test]
    fn build_command_passes_become_file_when_set() {
        let vars = BTreeMap::new();
        let run = PlaybookRun {
            remote_root: "/opt/fadogen/ansible",
            playbook: "playbooks/provision.yml",
            extra_vars: &vars,
            tags: &[],
            become_password_file: Some(".become-pass"),
        };
        let command = build_command(&run, None, "rid").unwrap();
        assert!(command.contains("--become-password-file '.become-pass'"));
    }

    #[test]
    fn cancel_kill_command_targets_marker_without_self_matching() {
        let cmd = cancel_kill_command("abc123");
        assert!(cmd.starts_with("pkill -TERM -f "));
        // The first marker character is bracketed so `pkill`'s own argv does not
        // match the pattern (a classic self-termination footgun).
        assert!(cmd.contains("[f]adogen_run_id=abc123"));
        assert!(
            !cmd.contains("'fadogen_run_id=abc123'"),
            "pkill pattern must not match its own argv"
        );
    }
}
