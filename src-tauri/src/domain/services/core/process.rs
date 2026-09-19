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
/// the secondary stream in system logs. Whichever logger reads stderr reads it
/// through the `startup_stderr` tap.
pub fn setup_process_logging(
    child: &mut std::process::Child,
    startup_stderr: &StartupStderr,
    config: LoggingConfig,
) {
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
                let stderr = startup_stderr.tap(stderr);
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
                let stderr = startup_stderr.tap(stderr);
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
    fn captured(&self) -> String {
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

/// A singleton's child between its spawn and its recording. Dropped with the
/// child still in it, a start abandoned during the readiness wait, it kills
/// the child and removes its PID file: the slot is empty, so nothing else
/// would.
struct StartingChild {
    /// `Some` until [`StartingChild::release`], which consumes the guard.
    child: Option<Child>,
    service: ServiceId,
}

impl StartingChild {
    fn child_mut(&mut self) -> &mut Child {
        self.child.as_mut().expect("held until release")
    }

    /// Hands the child over and disarms the guard.
    fn release(mut self) -> Child {
        self.child.take().expect("held until release")
    }
}

impl Drop for StartingChild {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let _ = child.kill();
        let _ = child.wait();
        let _ = pid::remove_pid_file(self.service.as_str());
    }
}

/// How long a singleton is given to listen on its port.
pub const SINGLETON_READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// What [`spawn_singleton`] launches, and how long it may take to answer.
pub struct SingletonProcess {
    pub service: ServiceId,
    pub command: std::process::Command,
    pub primary: PrimaryStream,
    pub ready_timeout: std::time::Duration,
}

/// Spawns a singleton service process with standard boilerplate:
/// already-running check, stdio piping, PID file, log setup, startup watch, and
/// recording the running process into `running` via the `make` constructor.
///
/// The caller builds the `Command` with service-specific args, supplies
/// `is_ready`, which is given the child's PID, and `make` to wrap the
/// [`SpawnedProcess`] into its concrete running-state type. The child is
/// recorded once [`wait_until_ready`] has seen it ready. One that dies or
/// stays silent is stopped, its PID file removed, and the slot left empty.
///
/// The single-`Option` slot is checked and filled under one write guard, held
/// across the readiness wait, so two concurrent starts can never both spawn:
/// the second waits for the guard, observes the occupied slot and is rejected
/// without spawning anything. Readers of the slot wait out the startup too.
pub async fn spawn_singleton<R: Send + Sync>(
    process: SingletonProcess,
    running: &RwLock<Option<R>>,
    emitter: EventEmitter,
    logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
    mut is_ready: impl FnMut(u32) -> Result<bool> + Send,
    make: impl FnOnce(SpawnedProcess) -> R + Send,
) -> Result<()> {
    let SingletonProcess {
        service,
        mut command,
        primary,
        ready_timeout,
    } = process;
    let mut guard = running.write().await;
    if guard.is_some() {
        return Err(ServiceError::AlreadyRunning(service.display_name().into()));
    }

    let child = command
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

    let startup_stderr = StartupStderr::default();
    let mut starting = StartingChild {
        child: Some(child),
        service,
    };
    setup_process_logging(
        starting.child_mut(),
        &startup_stderr,
        LoggingConfig {
            emitter,
            event_name: service.log_event(),
            buffer: Some(logs),
            max_lines: MAX_LOG_LINES,
            service_name: service.display_name().to_string(),
            primary,
        },
    );

    let outcome = wait_until_ready(
        starting.child_mut(),
        service.display_name(),
        &startup_stderr,
        ready_timeout,
        || is_ready(pid),
    )
    .await;
    let mut child = starting.release();

    if let Err(e) = outcome {
        let _ = tokio::task::spawn_blocking(move || {
            graceful_stop(&mut child, pid);
            if let Err(e) = pid::remove_pid_file(service.as_str()) {
                warn!(
                    "[{}] Failed to remove PID file: {}",
                    service.display_name(),
                    e
                );
            }
        })
        .await;
        return Err(e);
    }

    info!("[{}] Ready", service.display_name());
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

    /// What the singleton tests share: an emitter that drops its events, and
    /// an app data directory for the PID files.
    fn singleton_fixture() -> EventEmitter {
        let data = tempfile::tempdir().expect("tempdir").keep();
        crate::infra::paths::init_test_app_data_dir(data);
        Arc::new(|_: &str, _: serde_json::Value| {})
    }

    fn sh(service: ServiceId, script: &str) -> SingletonProcess {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        SingletonProcess {
            service,
            command,
            primary: PrimaryStream::Stderr,
            ready_timeout: Duration::from_secs(5),
        }
    }

    fn is_alive(pid: u32) -> bool {
        let pid = i32::try_from(pid).expect("PID fits an i32");
        // SAFETY: signal 0 delivers nothing, it only asks whether the PID exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    fn running_slot() -> RwLock<Option<SpawnedProcess>> {
        RwLock::new(None)
    }

    async fn stop_spawned(running: &RwLock<Option<SpawnedProcess>>) {
        if let Some(mut spawned) = running.write().await.take() {
            let _ = spawned.child.kill();
            let _ = spawned.child.wait();
        }
    }

    /// A singleton that dies in its first second is a failed start: nothing
    /// is recorded as running, and its PID file does not outlive it.
    #[tokio::test]
    async fn spawn_singleton_records_nothing_when_the_command_exits_at_once() {
        let emitter = singleton_fixture();
        let running = running_slot();

        let result = spawn_singleton(
            sh(ServiceId::Caddy, "exit 1"),
            &running,
            emitter,
            Arc::default(),
            |_| Ok(false),
            |spawned| spawned,
        )
        .await;

        match result {
            Err(ServiceError::InitFailed(detail)) => {
                assert!(detail.contains("exited during startup"), "got: {detail}");
            }
            other => panic!("expected InitFailed, got {:?}", other.err()),
        }
        assert!(running.read().await.is_none());
        assert_eq!(pid::read_pid_file(ServiceId::Caddy.as_str()), None);
    }

    /// A singleton the dynamic loader refuses names the library it misses.
    #[tokio::test]
    async fn spawn_singleton_names_the_missing_shared_library() {
        let emitter = singleton_fixture();
        let running = running_slot();

        let result = spawn_singleton(
            sh(
                ServiceId::Garage,
                &format!("echo '{LOADER_LINE}' >&2; exit 127"),
            ),
            &running,
            emitter,
            Arc::default(),
            |_| Ok(false),
            |spawned| spawned,
        )
        .await;

        match result {
            Err(ServiceError::MissingSharedLibrary { service, library }) => {
                assert_eq!(service, "Garage");
                assert_eq!(library, "libcrypt.so.1");
            }
            other => panic!("expected MissingSharedLibrary, got {:?}", other.err()),
        }
        assert!(running.read().await.is_none());
    }

    /// A singleton that stays alive without ever answering is stopped, not
    /// left behind.
    #[tokio::test]
    async fn spawn_singleton_stops_a_child_that_never_becomes_ready() {
        let emitter = singleton_fixture();
        let running = running_slot();
        let seen = Arc::new(parking_lot::Mutex::new(None));
        let seen_by_probe = seen.clone();

        let mut process = sh(ServiceId::Typesense, "exec sleep 30");
        process.ready_timeout = Duration::from_millis(300);
        let result = spawn_singleton(
            process,
            &running,
            emitter,
            Arc::default(),
            move |pid| {
                *seen_by_probe.lock() = Some(pid);
                Ok(false)
            },
            |spawned| spawned,
        )
        .await;

        assert!(result.is_err(), "a never-ready singleton must fail");
        assert!(running.read().await.is_none());
        let pid = seen.lock().expect("the probe was given the PID");
        assert!(!is_alive(pid), "PID {pid} is still alive");
    }

    /// A singleton that becomes ready is recorded, and what it writes after
    /// the tap is released still reaches its logs.
    #[tokio::test]
    async fn spawn_singleton_records_a_ready_child_and_keeps_its_logs_flowing() {
        let emitter = singleton_fixture();
        let running = running_slot();
        let logs: Arc<parking_lot::RwLock<VecDeque<String>>> = Arc::default();
        let dir = tempfile::tempdir().expect("tempdir");
        let ready = dir.path().join("ready");
        let script = format!(
            "echo early >&2; touch '{}'; sleep 1; echo late >&2; exec sleep 30",
            ready.display()
        );

        let result = spawn_singleton(
            sh(ServiceId::Mailpit, &script),
            &running,
            emitter,
            logs.clone(),
            move |_| Ok(ready.exists()),
            |spawned| spawned,
        )
        .await;

        assert!(result.is_ok(), "expected ready, got {:?}", result.err());
        let pid = running.read().await.as_ref().map(|spawned| spawned.pid);
        assert_eq!(pid::read_pid_file(ServiceId::Mailpit.as_str()), pid);

        let start = std::time::Instant::now();
        while !logs.read().iter().any(|line| line == "late") {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "the late line never reached the logs: {:?}",
                logs.read()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(logs.read().iter().any(|line| line == "early"));
        stop_spawned(&running).await;
    }

    /// A start abandoned during the wait takes its child with it: the slot is
    /// empty, so nothing else would ever stop that process.
    #[tokio::test]
    async fn spawn_singleton_kills_its_child_when_the_start_is_abandoned() {
        let emitter = singleton_fixture();
        let running = Arc::new(running_slot());
        let seen = Arc::new(parking_lot::Mutex::new(None));
        let seen_by_probe = seen.clone();
        let slot = running.clone();

        let start = tokio::spawn(async move {
            spawn_singleton(
                // Not a service whose PID file another test reads.
                sh(ServiceId::Garage, "exec sleep 30"),
                &slot,
                emitter,
                Arc::default(),
                move |pid| {
                    *seen_by_probe.lock() = Some(pid);
                    Ok(false)
                },
                |spawned| spawned,
            )
            .await
        });
        while seen.lock().is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        start.abort();
        let _ = start.await;

        assert!(running.read().await.is_none());
        let pid = seen.lock().expect("the probe was given the PID");
        assert!(!is_alive(pid), "PID {pid} is still alive");
    }

    /// The readiness wait sits under the slot's write guard, so a second start
    /// finds the slot filled instead of spawning beside the first.
    #[tokio::test]
    async fn spawn_singleton_spawns_once_under_two_concurrent_starts() {
        let emitter = singleton_fixture();
        let running = running_slot();
        let dir = tempfile::tempdir().expect("tempdir");
        let spawns = dir.path().join("spawns");
        let script = format!("echo $$ >> '{}'; exec sleep 30", spawns.display());
        let start = |polls: u32| {
            let mut polls_left = polls;
            let spawns = spawns.clone();
            spawn_singleton(
                sh(ServiceId::Reverb, &script),
                &running,
                emitter.clone(),
                Arc::default(),
                move |_| {
                    polls_left = polls_left.saturating_sub(1);
                    Ok(polls_left == 0 && spawns.exists())
                },
                |spawned| spawned,
            )
        };

        let (first, second) = tokio::join!(start(4), start(4));

        let outcomes = [first, second];
        assert_eq!(outcomes.iter().filter(|o| o.is_ok()).count(), 1);
        assert!(
            outcomes
                .iter()
                .any(|o| matches!(o, Err(ServiceError::AlreadyRunning(_)))),
            "the losing start must be told the service already runs"
        );
        let spawned = std::fs::read_to_string(&spawns).expect("spawn record");
        assert_eq!(spawned.lines().count(), 1, "spawned: {spawned:?}");
        stop_spawned(&running).await;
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
