//! Process management utilities and traits for local services.
//!
//! Provides common functionality for managing external processes:
//! - Output logging (stdout/stderr)
//! - Graceful shutdown (SIGTERM on Unix, kill on Windows)
//! - Process lifecycle trait

use crate::domain::services::core::ServiceId;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::singleton::MAX_LOG_LINES;
use crate::infra::error::InfraError;
use crate::infra::pid;
use crate::shared::event_emitter::EventEmitter;
use log::{debug, error, info, warn};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Stdio};
use std::sync::Arc;
use tokio::sync::RwLock;

/// Specifies which stream contains the primary logs for a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimaryStream {
    /// Primary logs on stderr (e.g., Caddy, Traefik)
    Stderr,
    /// Primary logs on stdout (e.g., Laravel artisan commands like Reverb)
    Stdout,
}

/// Spawns a thread that logs output from a process stream (stdout or stderr).
///
/// # Arguments
/// * `stream` - The stream to read from (stdout or stderr)
/// * `prefix` - Log prefix, e.g. "[Caddy stderr]" or "[PHP-FPM 8.4 stderr]"
/// * `error_filter` - Closure that returns true if a line should be logged as error
///
/// # Example
/// ```ignore
/// if let Some(stderr) = child.stderr.take() {
///     spawn_output_logger(stderr, "[Caddy stderr]", |line| {
///         line.contains("error") || line.contains("Error")
///     });
/// }
/// ```
pub fn spawn_output_logger<R, F>(stream: R, prefix: &str, error_filter: F)
where
    R: Read + Send + 'static,
    F: Fn(&str) -> bool + Send + 'static,
{
    let prefix = prefix.to_string();
    std::thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.lines().map_while(|r| r.ok()) {
            if error_filter(&line) {
                error!("{} {}", prefix, line);
            } else {
                info!("{} {}", prefix, line);
            }
        }
    });
}

/// Spawns a thread that logs all output as info (no error filtering).
fn spawn_info_logger<R>(stream: R, prefix: &str)
where
    R: Read + Send + 'static,
{
    let prefix = prefix.to_string();
    std::thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.lines().map_while(|r| r.ok()) {
            info!("{} {}", prefix, line);
        }
    });
}

/// Configuration for process log streaming.
pub struct LoggingConfig {
    pub emitter: EventEmitter,
    pub event_name: &'static str,
    pub buffer: Option<Arc<parking_lot::RwLock<VecDeque<String>>>>,
    pub max_lines: usize,
    pub service_name: String,
    pub primary: PrimaryStream,
}

/// Sets up logging for a child process:
/// - Primary stream → event_logger (frontend events + buffer)
/// - Secondary stream → info_logger (system logs only)
///
/// This ensures logs are not duplicated on the frontend while still capturing
/// the secondary stream in system logs.
pub fn setup_process_logging(child: &mut std::process::Child, config: LoggingConfig) {
    let LoggingConfig {
        emitter,
        event_name,
        buffer,
        max_lines,
        service_name,
        primary,
    } = config;
    match primary {
        PrimaryStream::Stderr => {
            if let Some(stderr) = child.stderr.take() {
                spawn_event_logger(emitter, stderr, event_name, buffer, max_lines);
            }
            if let Some(stdout) = child.stdout.take() {
                spawn_info_logger(stdout, &format!("[{} stdout]", service_name));
            }
        }
        PrimaryStream::Stdout => {
            if let Some(stdout) = child.stdout.take() {
                spawn_event_logger(emitter, stdout, event_name, buffer, max_lines);
            }
            if let Some(stderr) = child.stderr.take() {
                spawn_info_logger(stderr, &format!("[{} stderr]", service_name));
            }
        }
    }
}

/// Spawns a thread that emits output lines as events for frontend consumption,
/// optionally buffering them for later retrieval.
pub fn spawn_event_logger<R>(
    emitter: EventEmitter,
    stream: R,
    event_name: &'static str,
    buffer: Option<Arc<parking_lot::RwLock<VecDeque<String>>>>,
    max_lines: usize,
) where
    R: Read + Send + 'static,
{
    std::thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.lines().map_while(|r| r.ok()) {
            if let Some(ref buf) = buffer {
                let mut logs = buf.write();
                if logs.len() >= max_lines {
                    logs.pop_front();
                }
                logs.push_back(line.clone());
            }
            emitter.emit(event_name, serde_json::Value::String(line));
        }
    });
}

/// Gracefully stops a child process using the shared terminate_process logic.
pub fn graceful_stop(child: &mut Child, pid: u32) {
    pid::terminate_process(pid, std::time::Duration::from_secs(5), || {
        matches!(child.try_wait(), Ok(None))
    });
    // Ensure the child is fully reaped
    let _ = child.try_wait();
}

/// Waits for a freshly-spawned child to become ready, failing fast if it dies.
///
/// Polls `is_ready` until it returns `true`, while watching the child with
/// `try_wait()`. A service that exits during startup (bad config, port it can't
/// bind, missing dependency) is reported as a startup failure instead of being
/// recorded as "running" — closing the window where a dead process looks alive.
///
/// Returns an error if the child exits before becoming ready, if `is_ready`
/// itself errors, or if `timeout` elapses while the child is still alive but not
/// yet ready. The caller is responsible for stopping the child on error.
pub async fn wait_until_ready<F>(
    child: &mut Child,
    label: &str,
    timeout: std::time::Duration,
    mut is_ready: F,
) -> Result<()>
where
    F: FnMut() -> Result<bool>,
{
    let start = std::time::Instant::now();
    let poll_interval = std::time::Duration::from_millis(100);

    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Err(ServiceError::InitFailed(format!(
                    "{label} exited during startup ({status})"
                )));
            }
            Ok(None) => {}
            Err(e) => {
                return Err(ServiceError::InitFailed(format!(
                    "{label} could not be monitored during startup: {e}"
                )));
            }
        }

        if is_ready()? {
            return Ok(());
        }

        if start.elapsed() >= timeout {
            return Err(ServiceError::InitFailed(format!(
                "{label} did not become ready within {timeout:?}"
            )));
        }

        tokio::time::sleep(poll_interval).await;
    }
}

/// Trait for types that wrap a running child process.
pub trait ManagedProcess {
    fn child_mut(&mut self) -> &mut Child;
    fn pid(&self) -> u32;
}

/// Stops a running service behind an `Arc<RwLock<Option<T>>>`.
pub async fn stop_service<T: ManagedProcess + Send + 'static>(
    running: Arc<RwLock<Option<T>>>,
    service: ServiceId,
) {
    info!("[{}] Stopping server...", service.display_name());
    let Some(mut proc) = running.write().await.take() else {
        debug!("[{}] Was not running", service.display_name());
        return;
    };
    let pid = proc.pid();
    let service_str = service.as_str().to_string();
    let display = service.display_name().to_string();

    let _ = tokio::task::spawn_blocking(move || {
        graceful_stop(proc.child_mut(), pid);
        if let Err(e) = pid::remove_pid_file(&service_str) {
            warn!("[{}] Failed to remove PID file: {}", display, e);
        }
    })
    .await;

    info!("[{}] Stopped successfully", service.display_name());
}

/// Result of spawning a singleton service process.
pub struct SpawnedProcess {
    pub child: Child,
    pub pid: u32,
}

/// Spawns a singleton service process with standard boilerplate:
/// already-running check, stdio piping, PID file, log setup, and recording the
/// running process into `running` via the `make` constructor.
///
/// The caller builds the `Command` with service-specific args and supplies
/// `make` to wrap the [`SpawnedProcess`] into its concrete running-state type.
/// The single-`Option` slot is checked and filled under one held write guard
/// (no `.await` in between), so two concurrent starts can never both spawn — the
/// second observes the occupied slot and is rejected without spawning anything.
pub async fn spawn_singleton<R: Send>(
    service: ServiceId,
    running: &RwLock<Option<R>>,
    mut command: std::process::Command,
    emitter: EventEmitter,
    logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
    primary: PrimaryStream,
    make: impl FnOnce(SpawnedProcess) -> R + Send,
) -> Result<()> {
    let mut guard = running.write().await;
    if guard.is_some() {
        return Err(ServiceError::AlreadyRunning(service.display_name().into()));
    }

    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            error!("[{}] Spawn failed: {}", service.display_name(), e);
            InfraError::Io(e)
        })?;

    let pid = child.id();
    info!("[{}] Started with PID {}", service.display_name(), pid);

    if let Err(e) = pid::write_pid_file(service.as_str(), pid) {
        warn!(
            "[{}] Failed to write PID file: {}",
            service.display_name(),
            e
        );
    }

    setup_process_logging(
        &mut child,
        LoggingConfig {
            emitter,
            event_name: service.log_event(),
            buffer: Some(logs),
            max_lines: MAX_LOG_LINES,
            service_name: service.display_name().to_string(),
            primary,
        },
    );

    *guard = Some(make(SpawnedProcess { child, pid }));
    Ok(())
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::Duration;

    /// A child that exits before ever becoming ready must be reported as a
    /// startup failure, not silently treated as running.
    #[tokio::test]
    async fn wait_until_ready_fails_when_child_exits_during_startup() {
        let mut child = Command::new("sh")
            .args(["-c", "exit 1"])
            .spawn()
            .expect("spawn sh");

        let result = wait_until_ready(&mut child, "test-service", Duration::from_secs(5), || {
            Ok(false)
        })
        .await;

        let err = result.expect_err("a process that exits must fail startup");
        assert!(
            err.to_string().contains("exited during startup"),
            "unexpected error: {err}"
        );
    }

    /// Once the readiness probe is satisfied, startup succeeds.
    #[tokio::test]
    async fn wait_until_ready_succeeds_when_probe_is_satisfied() {
        let mut child = Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");

        let mut polls = 0;
        let result = wait_until_ready(&mut child, "test-service", Duration::from_secs(5), || {
            polls += 1;
            Ok(polls >= 2)
        })
        .await;

        assert!(result.is_ok(), "expected ready, got {result:?}");
        let _ = child.kill();
        let _ = child.wait();
    }

    /// A live-but-never-ready child fails once the timeout elapses.
    #[tokio::test]
    async fn wait_until_ready_times_out_when_never_ready() {
        let mut child = Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");

        let result = wait_until_ready(
            &mut child,
            "test-service",
            Duration::from_millis(300),
            || Ok(false),
        )
        .await;

        let err = result.expect_err("a never-ready process must time out");
        assert!(
            err.to_string().contains("did not become ready"),
            "unexpected error: {err}"
        );
        let _ = child.kill();
        let _ = child.wait();
    }
}
