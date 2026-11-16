//! Runs a playbook on the target itself via `ansible-playbook -c local`.

use std::collections::BTreeMap;

use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::model::ProvisioningEvent;
use super::output::{LineAssembler, summarize_failures, task_label};
use super::transfer;
use crate::infra::error::{InfraError, Result};
use crate::infra::ssh::{SshChunk, SshClient};
use crate::shared::shell::Script;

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

    let script = playbook_script(run, vars_file.as_deref(), &run_id)?;

    let mut assembler = LineAssembler::new();
    let mut transcript: Vec<String> = Vec::new();

    let outcome = {
        let stream = ssh.exec_streaming(&script, |chunk| {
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
                if let Ok(kill) = cancel_kill_script(&run_id) {
                    let _ = ssh.exec(&kill).await;
                }
                None
            }
        }
    };

    // Best-effort cleanup of the staged vars file, whatever the outcome.
    if let Some(Ok(remove)) = vars_file.as_deref().map(transfer::remove_file) {
        let _ = ssh.exec(&remove).await;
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
    let chmod = ssh.exec(&transfer::make_private(&path)?).await?;
    if !chmod.success() {
        // Don't leave a secret-bearing file behind at default perms on failure.
        let _ = ssh.exec(&transfer::remove_file(&path)?).await;
        return Err(InfraError::Ssh(format!(
            "failed to secure extra-vars file (exit {})",
            chmod.exit_code
        )));
    }
    Ok(Some(path))
}

/// Runs each playbook named by the script's positional parameters, in
/// order, from `ANSIBLE_ROOT` over a local connection, and stops at the first
/// that fails, with its exit code. The optional words are left out when
/// their variable is empty.
const PLAYBOOKS: &str = r#"for playbook do
  (
    cd "$ANSIBLE_ROOT" &&
    export PATH="$HOME/.local/bin:$PATH" &&
    ansible-playbook -i 'localhost,' -c local "$playbook" \
      ${VARS_FILE:+-e "@$VARS_FILE"} \
      -e "$RUN_MARKER" \
      ${TAGS:+--tags "$TAGS"} \
      ${BECOME_FILE:+--become-password-file "$BECOME_FILE"}
  ) || exit
done"#;

/// The script of an on-target (local connection) run of `playbooks`, each
/// a path relative to `remote_root`.
pub(super) fn playbooks_script(
    remote_root: &str,
    playbooks: &[&str],
    tags: &[String],
    become_password_file: Option<&str>,
    vars_file: Option<&str>,
    run_id: &str,
) -> Result<Script> {
    let mut script = Script::new();
    script
        .var("ANSIBLE_ROOT", remote_root)?
        // The command runs from `remote_root` and the vars file is staged
        // directly under it, so it is named relative to it. Its full
        // `{remote_root}/...` path would re-resolve against the changed
        // working directory and double the prefix.
        .var(
            "VARS_FILE",
            vars_file.map_or("", |path| path.rsplit('/').next().unwrap_or(path)),
        )?
        // Per-run marker (a no-op ansible var) present in argv so
        // cancellation can target exactly this run with `pkill -f`.
        .var("RUN_MARKER", run_marker(run_id))?
        .var("TAGS", tags.join(","))?
        .var("BECOME_FILE", become_password_file.unwrap_or(""))?;
    for playbook in playbooks {
        script.arg(playbook)?;
    }
    script.line(PLAYBOOKS);
    Ok(script)
}

/// The script of the single playbook `run`.
fn playbook_script(run: &PlaybookRun<'_>, vars_file: Option<&str>, run_id: &str) -> Result<Script> {
    playbooks_script(
        run.remote_root,
        &[run.playbook],
        run.tags,
        run.become_password_file,
        vars_file,
        run_id,
    )
}

/// The no-op ansible variable carrying the per-run id, present in the remote argv.
fn run_marker(run_id: &str) -> String {
    format!("fadogen_run_id={run_id}")
}

/// The pattern that matches a run's marker in the argv of its processes.
/// Bracketing the first character keeps the `pkill` that carries it from
/// matching its own argv and terminating itself: `[f]adogen...` matches the
/// literal `fadogen...` in the run's argv but not the bracketed form.
fn cancel_pattern(run_id: &str) -> String {
    let marker = run_marker(run_id);
    format!("[{}]{}", &marker[..1], &marker[1..])
}

/// Terminates a cancelled run, matched by its argv marker.
fn cancel_kill_script(run_id: &str) -> Result<Script> {
    let mut script = Script::new();
    script.var("PATTERN", cancel_pattern(run_id))?;
    script.line("pkill -TERM -f \"$PATTERN\"");
    Ok(script)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::infra::ssh::run_like_a_server;
    use crate::shared::test_exec::write_executable;
    use std::path::Path;

    /// A home whose `.local/bin` holds an `ansible-playbook` that prints its
    /// working directory, then each of its arguments.
    fn home_with_fake_ansible() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".local/bin")).unwrap();
        write_executable(
            &home.path().join(".local/bin/ansible-playbook"),
            "#!/bin/sh\npwd\nfor a do printf '[%s]' \"$a\"; done\necho\n[ ! -e fail ] || exit 4\n",
            0o700,
        );
        home
    }

    fn run(script: &Script, home: &Path) -> std::process::Output {
        run_like_a_server(script, b"", |command| {
            command.current_dir(home).env("HOME", home);
        })
    }

    fn root_in(home: &Path, name: &str) -> String {
        let root = home.join(name);
        std::fs::create_dir_all(&root).unwrap();
        root.to_str().unwrap().to_string()
    }

    #[test]
    fn a_run_passes_every_value_as_one_word_from_the_root() {
        let home = home_with_fake_ansible();
        let root = root_in(home.path(), "it's $(touch WITNESS) `id` *");
        let tags = vec!["fire wall".to_string(), "$HOME".to_string()];
        let script = playbooks_script(
            &root,
            &["playbooks/a b.yml"],
            &tags,
            Some(".become 'pass'"),
            Some(&format!("{root}/.fadogen-extra-vars-x.json")),
            "abc123",
        )
        .unwrap();
        let output = run(&script, home.path());
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!(
                "{root}\n[-i][localhost,][-c][local][playbooks/a b.yml][-e][@.fadogen-extra-vars-x.json]\
                 [-e][fadogen_run_id=abc123][--tags][fire wall,$HOME]\
                 [--become-password-file][.become 'pass']\n"
            )
        );
        assert!(!home.path().join("WITNESS").exists());
        assert!(!Path::new(&root).join("WITNESS").exists());
    }

    #[test]
    fn empty_options_leave_their_words_out() {
        let home = home_with_fake_ansible();
        let root = root_in(home.path(), "root");
        let script = playbooks_script(&root, &["p.yml"], &[], None, None, "rid").unwrap();
        let output = run(&script, home.path());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("{root}\n[-i][localhost,][-c][local][p.yml][-e][fadogen_run_id=rid]\n")
        );
    }

    #[test]
    fn playbooks_run_in_order_and_the_first_failure_stops_the_rest() {
        let home = home_with_fake_ansible();
        let root = root_in(home.path(), "root");
        let script =
            playbooks_script(&root, &["one.yml", "two.yml"], &[], None, None, "rid").unwrap();
        let output = run(&script, home.path());
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.find("[one.yml]").unwrap() < stdout.find("[two.yml]").unwrap());

        std::fs::write(Path::new(&root).join("fail"), "").unwrap();
        let output = run(&script, home.path());
        assert_eq!(output.status.code(), Some(4));
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains("[one.yml]"));
        assert!(!stdout.contains("[two.yml]"));
    }

    #[test]
    fn the_cancel_pattern_matches_the_run_but_not_itself() {
        let pattern = cancel_pattern("abc123");
        assert_eq!(pattern, "[f]adogen_run_id=abc123");
        let regex = |text: &str| {
            std::process::Command::new("grep")
                .args(["-q", "--", &pattern])
                .stdin(std::process::Stdio::piped())
                .spawn()
                .and_then(|mut child| {
                    use std::io::Write;
                    child.stdin.take().unwrap().write_all(text.as_bytes())?;
                    child.wait()
                })
                .unwrap()
                .success()
        };
        assert!(regex("ansible-playbook -e fadogen_run_id=abc123"));
        assert!(!regex("pkill -TERM -f [f]adogen_run_id=abc123"));
    }

    #[test]
    fn the_extra_vars_file_is_secured_and_removed_by_its_path() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("it's $(id).json");
        std::fs::write(&path, "{}").unwrap();
        let remove = transfer::remove_file(path.to_str().unwrap()).unwrap();
        assert!(run(&remove, home.path()).status.success());
        assert!(!path.exists());
    }
}
