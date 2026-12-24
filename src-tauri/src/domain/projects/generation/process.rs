use crate::domain::projects::error::ProjectError;
use crate::infra::{command::silent_cmd, paths};
use crate::shared::constants::events as event_names;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events::ProjectGenerationLog;
use fadogen_shim::projects;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

type Result<T> = crate::domain::projects::error::Result<T>;

/// The process seam of the generation: every command a step builds goes
/// through it, so an orchestration test replays scripted answers instead of
/// starting a process.
pub trait CommandRunner: Send + Sync {
    /// Runs `cmd` to completion and returns its stdout. `step_name` names the
    /// gesture in errors, and `emitter`, when given, receives the output lines.
    fn run(
        &self,
        cmd: Command,
        step_name: &str,
        emitter: Option<&EventEmitter>,
    ) -> impl Future<Output = Result<String>> + Send;
}

/// [`CommandRunner`] that spawns the real process.
#[derive(Debug, Default, Clone, Copy)]
pub struct SpawningCommands;

impl CommandRunner for SpawningCommands {
    async fn run(
        &self,
        cmd: Command,
        step_name: &str,
        emitter: Option<&EventEmitter>,
    ) -> Result<String> {
        run_command(cmd, step_name, emitter).await
    }
}

/// Runs a command via spawn_blocking, returns stdout on success.
/// When `emitter` is provided, streams stdout/stderr lines as `ProjectGenerationLog` events.
async fn run_command(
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
        // Laravel CLI reports non-interactive errors as JSON on stdout.
        if step_name == "laravel new"
            && stderr_text.is_empty()
            && let Ok(json) = serde_json::from_str::<serde_json::Value>(&stdout_text)
            && let Some(message) = json["error"].as_str()
        {
            return Err(ProjectError::GenerationFailed {
                step: step_name.to_string(),
                detail: message.to_owned(),
            });
        }
        let code = exit_status.code().unwrap_or(-1);
        return Err(ProjectError::CommandFailed {
            command: step_name.to_string(),
            exit_code: code,
            stderr: stderr_text,
        });
    }

    Ok(stdout_text)
}

/// The development tooling a generation drives, resolved by the caller for
/// the PHP version of the request. The domain receives the paths and never
/// reads the app directories itself.
#[derive(Debug, Clone)]
pub struct GenerationTooling {
    /// The requested PHP version.
    pub php_version: String,
    /// The PHP CLI binary of the requested version.
    pub php_cli: PathBuf,
    /// The config directory that version loads its php.ini from.
    pub php_config_dir: PathBuf,
    pub composer_phar: PathBuf,
    /// The located `vp`, `None` when it is not installed.
    pub vp: Option<PathBuf>,
    /// The local certificate and key the Vite dev server is pointed at.
    pub server_cert: PathBuf,
    pub server_key: PathBuf,
    /// The search path of every PHP command: Composer, Artisan and the
    /// scripts they run start `php`, `composer`, `npm` or `frankenphp` by
    /// their names, and the app's own come before the machine's.
    pub path: OsString,
}

impl GenerationTooling {
    /// Creates a PHP command: php <args...>
    pub fn php_command(&self, cwd: &Path, args: &[&OsStr]) -> Command {
        let mut cmd = paths::php_command_at(&self.php_cli, &self.php_config_dir);
        let (host, only) = projects::HOST_OVERRIDE;
        cmd.env("PATH", &self.path)
            // The project has no `.tool-versions` yet and its pod does not run:
            // a `php` started by its name is told which one to be.
            .env(host, only)
            .env(projects::VERSION_OVERRIDE, &self.php_version);
        cmd.args(args);
        cmd.current_dir(cwd);
        cmd
    }

    /// Creates a composer command: php <composer.phar> <args...>
    pub fn composer_command(&self, cwd: &Path, args: &[&str]) -> Command {
        let mut cmd = self.php_command(cwd, &[self.composer_phar.as_os_str()]);
        cmd.args(args);
        cmd
    }

    /// Creates an artisan command: php artisan <args...>
    pub fn artisan_command(&self, cwd: &Path, args: &[&str]) -> Command {
        let mut cmd = self.php_command(cwd, &[OsStr::new("artisan")]);
        cmd.args(args);
        cmd
    }

    /// Creates a JS package manager command via `vp`, which auto-detects the
    /// package manager (npm/pnpm/yarn/bun) from the lockfile present in the
    /// project directory.
    pub fn js_command(
        &self,
        manager: super::model::JsPackageManager,
        cwd: &Path,
        args: &[&str],
    ) -> Command {
        // Without a located vp, the PATH lookup makes the spawn fail through
        // the generation step's usual error.
        let mut cmd = self.vp.as_deref().map_or_else(
            || silent_cmd("vp"),
            crate::domain::services::vp::service::vp_cmd_at,
        );
        cmd.args(args);
        cmd.current_dir(cwd);
        log::debug!(
            "[Generation] js_command: {:?} {} (cwd={})",
            manager,
            args.join(" "),
            cwd.display()
        );
        cmd
    }
}
