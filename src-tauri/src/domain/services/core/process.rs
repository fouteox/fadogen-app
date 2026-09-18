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
    /// Primary logs on stderr (e.g., Caddy)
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

/// What the dynamic loader writes before the library's name when it cannot
/// start a program.
const LOADER_PREFIX: &str = "error while loading shared libraries: ";

/// What it writes after the name when the library is absent. Its other
/// complaints, a wrong ELF class or a truncated file, are about a library it
/// did find.
const LOADER_NOT_FOUND: &str = ": cannot open shared object file";

/// Names the shared library the dynamic loader could not find, from a
/// process's error output.
pub fn missing_shared_library(stderr: &str) -> Option<&str> {
    stderr.lines().find_map(|line| {
        let (_, rest) = line.split_once(LOADER_PREFIX)?;
        let (library, _) = rest.split_once(LOADER_NOT_FOUND)?;
        let library = library.trim();
        (!library.is_empty()).then_some(library)
    })
}

/// How much of the startup error output is kept. The loader's line is the
/// first thing a program it refuses ever writes.
const STARTUP_STDERR_CAP: usize = 8 * 1024;

/// How long an exited child's error output is given to reach its reader. The
/// pipe closes with the child, unless a process it left behind still holds it.
const STARTUP_STDERR_DRAIN: std::time::Duration = std::time::Duration::from_millis(500);

#[derive(Default)]
struct Capture {
    head: Vec<u8>,
    tapped: bool,
    closed: bool,
    released: bool,
}

/// What a child wrote on its error output while it was starting.
///
/// The services hand their child's stderr to a logger thread, so
/// [`wait_until_ready`] cannot read it. [`StartupStderr::tap`] sits between
/// the pipe and that reader and keeps a copy of the head, until the startup
/// is settled.
#[derive(Clone, Default)]
pub struct StartupStderr {
    capture: Arc<parking_lot::Mutex<Capture>>,
}

impl StartupStderr {
    /// Wraps `stream` for its reader, which sees the same bytes.
    pub fn tap<R: Read>(&self, stream: R) -> TappedStderr<R> {
        self.capture.lock().tapped = true;
        TappedStderr {
            stream,
            capture: self.capture.clone(),
        }
    }

    /// The head copied so far.
    pub fn captured(&self) -> String {
        String::from_utf8_lossy(&self.capture.lock().head).into_owned()
    }

    /// The head, once the reader has reached the end of the stream or
    /// [`STARTUP_STDERR_DRAIN`] has passed. Without a tap there is nothing to
    /// wait for.
    async fn drained(&self) -> String {
        let start = std::time::Instant::now();
        loop {
            {
                let capture = self.capture.lock();
                if !capture.tapped || capture.closed {
                    break;
                }
            }
            if start.elapsed() >= STARTUP_STDERR_DRAIN {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        self.captured()
    }

    /// Ends the copy and drops what it held.
    fn release(&self) {
        let mut capture = self.capture.lock();
        capture.released = true;
        capture.head = Vec::new();
    }
}

/// A child's stderr, read through [`StartupStderr::tap`].
pub struct TappedStderr<R> {
    stream: R,
    capture: Arc<parking_lot::Mutex<Capture>>,
}

impl<R: Read> Read for TappedStderr<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let read = self.stream.read(buf)?;
        let mut capture = self.capture.lock();
        if read == 0 {
            capture.closed = true;
        } else if !capture.released {
            let room = STARTUP_STDERR_CAP.saturating_sub(capture.head.len());
            capture.head.extend_from_slice(&buf[..read.min(room)]);
        }
        Ok(read)
    }
}

impl<R> Drop for TappedStderr<R> {
    fn drop(&mut self) {
        self.capture.lock().closed = true;
    }
}

/// Waits for a freshly-spawned child to become ready, failing fast if it dies.
///
/// Polls `is_ready` until it returns `true`, while watching the child with
/// `try_wait()`. A service that exits during startup (bad config, port it can't
/// bind, missing dependency) is reported as a startup failure instead of being
/// recorded as "running", closing the window where a dead process looks alive.
///
/// A child the dynamic loader refused, its error output naming a shared
/// library that cannot be opened, fails with
/// [`ServiceError::MissingSharedLibrary`]. `stderr` is the tap its error
/// output is read through, and the copy ends when this returns.
///
/// Returns an error if the child exits before becoming ready, if `is_ready`
/// itself errors, or if `timeout` elapses while the child is still alive but not
/// yet ready. The caller is responsible for stopping the child on error.
pub async fn wait_until_ready<F>(
    child: &mut Child,
    label: &str,
    stderr: &StartupStderr,
    timeout: std::time::Duration,
    is_ready: F,
) -> Result<()>
where
    F: FnMut() -> Result<bool>,
{
    let outcome = watch_startup(child, label, stderr, timeout, is_ready).await;
    stderr.release();
    outcome
}

async fn watch_startup<F>(
    child: &mut Child,
    label: &str,
    stderr: &StartupStderr,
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
                if let Some(library) = missing_shared_library(&stderr.drained().await) {
                    return Err(ServiceError::MissingSharedLibrary {
                        service: label.to_string(),
                        library: library.to_string(),
                    });
                }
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
/// (no `.await` in between), so two concurrent starts can never both spawn, the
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

        let result = wait_until_ready(
            &mut child,
            "test-service",
            &StartupStderr::default(),
            Duration::from_secs(5),
            || Ok(false),
        )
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
        let result = wait_until_ready(
            &mut child,
            "test-service",
            &StartupStderr::default(),
            Duration::from_secs(5),
            || {
                polls += 1;
                Ok(polls >= 2)
            },
        )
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
            &StartupStderr::default(),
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

    /// The line measured on Fedora 42 by issue 208, as PHP-FPM wrote it.
    const LOADER_LINE: &str = "php-fpm: error while loading shared libraries: libcrypt.so.1: cannot open shared object file: No such file or directory";

    #[test]
    fn missing_shared_library_names_the_library_of_the_measured_line() {
        assert_eq!(missing_shared_library(LOADER_LINE), Some("libcrypt.so.1"));
    }

    #[test]
    fn missing_shared_library_finds_the_line_among_others() {
        let stderr = format!("first line\n{LOADER_LINE}\nlast line\n");
        assert_eq!(missing_shared_library(&stderr), Some("libcrypt.so.1"));
    }

    #[test]
    fn missing_shared_library_reads_nothing_in_any_other_output() {
        for stderr in [
            "",
            "[18-Sep-2026 10:00:00] ERROR: unable to bind listening socket for address '127.0.0.1:9084'",
            "error while loading shared libraries",
            // The loader found the library and refused it: nothing is missing.
            "php-fpm: error while loading shared libraries: libcrypt.so.1: wrong ELF class: ELFCLASS32",
        ] {
            assert_eq!(missing_shared_library(stderr), None, "read from: {stderr}");
        }
    }

    /// Spawns `sh -c script` with its error output read by a logger through
    /// the tap, as the services do.
    fn spawn_tapped(script: &str) -> (Child, StartupStderr) {
        let mut child = Command::new("sh")
            .args(["-c", script])
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn sh");
        let stderr = StartupStderr::default();
        let stream = child.stderr.take().expect("piped stderr");
        spawn_output_logger(stderr.tap(stream), "[test stderr]", |_| false);
        (child, stderr)
    }

    /// A service the dynamic loader refuses to start is reported by the name
    /// of the library it misses, not by its exit status.
    #[tokio::test]
    async fn wait_until_ready_names_the_missing_shared_library() {
        let (mut child, stderr) = spawn_tapped(&format!("echo '{LOADER_LINE}' >&2; exit 127"));

        let result = wait_until_ready(
            &mut child,
            "PHP-FPM 8.4",
            &stderr,
            Duration::from_secs(5),
            || Ok(false),
        )
        .await;

        match result {
            Err(ServiceError::MissingSharedLibrary { service, library }) => {
                assert_eq!(service, "PHP-FPM 8.4");
                assert_eq!(library, "libcrypt.so.1");
            }
            other => panic!("expected MissingSharedLibrary, got {other:?}"),
        }
    }

    /// Any other startup death keeps the error it had.
    #[tokio::test]
    async fn wait_until_ready_keeps_its_error_for_any_other_death() {
        let (mut child, stderr) = spawn_tapped("echo 'unable to bind' >&2; exit 127");

        let result = wait_until_ready(
            &mut child,
            "PHP-FPM 8.4",
            &stderr,
            Duration::from_secs(5),
            || Ok(false),
        )
        .await;

        match result {
            Err(ServiceError::InitFailed(detail)) => {
                assert!(detail.contains("exited during startup"), "got: {detail}");
            }
            other => panic!("expected InitFailed, got {other:?}"),
        }
    }

    /// The copy stops at readiness: a service that talks for days keeps none
    /// of it here.
    #[tokio::test]
    async fn wait_until_ready_stops_copying_once_the_child_is_ready() {
        let (mut child, stderr) = spawn_tapped("sleep 0.5; echo late >&2; sleep 30");

        let result = wait_until_ready(
            &mut child,
            "test-service",
            &stderr,
            Duration::from_secs(5),
            || Ok(true),
        )
        .await;
        assert!(result.is_ok(), "expected ready, got {result:?}");

        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(stderr.captured(), "");
        let _ = child.kill();
        let _ = child.wait();
    }
}
