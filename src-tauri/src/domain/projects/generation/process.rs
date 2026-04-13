use crate::domain::projects::error::ProjectError;
use crate::infra::{command::silent_cmd, paths};
use crate::shared::constants::events as event_names;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events::ProjectGenerationLog;
use std::path::Path;
use std::process::{Command, Stdio};

type Result<T> = crate::domain::projects::error::Result<T>;

/// Runs a command via spawn_blocking, returns stdout on success.
/// When `emitter` is provided, streams stdout/stderr lines as `ProjectGenerationLog` events.
pub async fn run_command(
    cmd: Command,
    step_name: &str,
    emitter: Option<&EventEmitter>,
) -> Result<String> {
    match emitter {
        Some(emitter) => run_command_streaming(cmd, step_name, emitter).await,
        None => run_command_buffered(cmd, step_name).await,
    }
}

async fn run_command_buffered(mut cmd: Command, step_name: &str) -> Result<String> {
    let step = step_name.to_string();
    let output = tokio::task::spawn_blocking(move || cmd.output())
        .await
        .map_err(|e| ProjectError::GenerationFailed {
            step: step.clone(),
            detail: format!("Task join error: {e}"),
        })?
        .map_err(|e| ProjectError::GenerationFailed {
            step: step.clone(),
            detail: format!("Failed to spawn process: {e}"),
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        let code = output.status.code().unwrap_or(-1);
        return Err(ProjectError::CommandFailed {
            command: step,
            exit_code: code,
            stderr,
        });
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

async fn run_command_streaming(
    mut cmd: Command,
    step_name: &str,
    emitter: &EventEmitter,
) -> Result<String> {
    use std::io::{BufRead, BufReader};

    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let step = step_name.to_string();
    let emitter = emitter.clone();

    let (exit_status, stdout_text, stderr_text) = tokio::task::spawn_blocking(move || {
        let mut child = cmd.spawn().map_err(|e| ProjectError::GenerationFailed {
            step: step.clone(),
            detail: format!("Failed to spawn process: {e}"),
        })?;

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let emitter_for_stdout = emitter.clone();
        let stdout_handle = std::thread::spawn(move || {
            let mut lines = Vec::new();
            if let Some(stdout) = stdout {
                for line in BufReader::new(stdout).lines().map_while(|r| r.ok()) {
                    emitter_for_stdout.emit_serialized(
                        event_names::PROJECT_GENERATION_LOG,
                        &ProjectGenerationLog { line: line.clone() },
                    );
                    lines.push(line);
                }
            }
            lines.join("\n")
        });

        let emitter_for_stderr = emitter.clone();
        let stderr_handle = std::thread::spawn(move || {
            let mut lines = Vec::new();
            if let Some(stderr) = stderr {
                for line in BufReader::new(stderr).lines().map_while(|r| r.ok()) {
                    emitter_for_stderr.emit_serialized(
                        event_names::PROJECT_GENERATION_LOG,
                        &ProjectGenerationLog { line: line.clone() },
                    );
                    lines.push(line);
                }
            }
            lines.join("\n")
        });

        let status = child.wait().map_err(|e| ProjectError::GenerationFailed {
            step: step.clone(),
            detail: format!("Failed to wait for process: {e}"),
        })?;

        let stdout_text = stdout_handle.join().unwrap_or_default();
        let stderr_text = stderr_handle.join().unwrap_or_default();

        Ok::<_, ProjectError>((status, stdout_text, stderr_text))
    })
    .await
    .map_err(|e| ProjectError::GenerationFailed {
        step: step_name.to_string(),
        detail: format!("Task join error: {e}"),
    })??;

    if !exit_status.success() {
        let code = exit_status.code().unwrap_or(-1);
        return Err(ProjectError::CommandFailed {
            command: step_name.to_string(),
            exit_code: code,
            stderr: stderr_text,
        });
    }

    Ok(stdout_text)
}

/// Creates a composer command: php <composer.phar> <args...>
pub fn composer_command(php_version: &str, cwd: &Path, args: &[&str]) -> Result<Command> {
    let mut cmd = paths::php_command(php_version)?;
    cmd.arg(paths::composer_phar_path()?);
    cmd.args(args);
    cmd.current_dir(cwd);
    Ok(cmd)
}

/// Creates an artisan command: php artisan <args...>
pub fn artisan_command(php_version: &str, cwd: &Path, args: &[&str]) -> Result<Command> {
    let mut cmd = paths::php_command(php_version)?;
    cmd.arg("artisan");
    cmd.args(args);
    cmd.current_dir(cwd);
    Ok(cmd)
}

/// Creates a JS package manager command.
/// Bun is called directly. npm/pnpm/yarn go through `vp` which auto-detects
/// the package manager from the lockfile present in the project directory.
pub fn js_command(
    manager: super::model::JsPackageManager,
    cwd: &Path,
    args: &[&str],
) -> Result<Command> {
    use super::model::JsPackageManager;
    let mut cmd = match manager {
        JsPackageManager::Bun => silent_cmd(paths::bun_binary_path()?),
        JsPackageManager::Npm | JsPackageManager::Pnpm | JsPackageManager::Yarn => silent_cmd("vp"),
    };
    cmd.args(args);
    cmd.current_dir(cwd);
    log::debug!(
        "[Generation] js_command: {:?} {} (cwd={})",
        manager,
        args.join(" "),
        cwd.display()
    );
    Ok(cmd)
}

/// Creates a git command in the given directory.
pub fn git_command(cwd: &Path, args: &[&str]) -> Command {
    let mut cmd = silent_cmd("git");
    cmd.args(args);
    cmd.current_dir(cwd);
    cmd
}
