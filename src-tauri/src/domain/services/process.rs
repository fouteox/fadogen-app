//! Process management utilities and traits for local services.
//!
//! Provides common functionality for managing external processes:
//! - Output logging (stdout/stderr)
//! - Graceful shutdown (SIGTERM on Unix, kill on Windows)
//! - Process lifecycle trait

#![allow(dead_code)]

use chrono::{DateTime, Utc};
use log::{error, info};
use std::io::{BufRead, BufReader, Read};
use std::process::Child;
use tauri::Emitter;
use thiserror::Error;

// ============================================================================
// PROCESS UTILITIES
// ============================================================================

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
///
/// # Arguments
/// * `stream` - The stream to read from
/// * `prefix` - Log prefix
pub fn spawn_info_logger<R>(stream: R, prefix: &str)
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

/// Sets up logging for a child process:
/// - Primary stream → event_logger (frontend events + buffer)
/// - Secondary stream → info_logger (system logs only)
///
/// This ensures logs are not duplicated on the frontend while still capturing
/// the secondary stream in system logs.
pub fn setup_process_logging(
    child: &mut std::process::Child,
    app: tauri::AppHandle,
    event_name: &'static str,
    buffer: Option<std::sync::Arc<std::sync::RwLock<std::collections::VecDeque<String>>>>,
    max_lines: usize,
    service_name: &str,
    primary: PrimaryStream,
) {
    match primary {
        PrimaryStream::Stderr => {
            if let Some(stderr) = child.stderr.take() {
                spawn_event_logger(app, stderr, event_name, buffer, max_lines);
            }
            if let Some(stdout) = child.stdout.take() {
                spawn_info_logger(stdout, &format!("[{} stdout]", service_name));
            }
        }
        PrimaryStream::Stdout => {
            if let Some(stdout) = child.stdout.take() {
                spawn_event_logger(app, stdout, event_name, buffer, max_lines);
            }
            if let Some(stderr) = child.stderr.take() {
                spawn_info_logger(stderr, &format!("[{} stderr]", service_name));
            }
        }
    }
}

/// Spawns a thread that emits output lines as Tauri events for frontend consumption.
///
/// # Arguments
/// * `app` - Tauri app handle for emitting events
/// * `stream` - The stream to read from (stdout or stderr)
/// * `event_name` - Event name to emit (e.g., "caddy:log")
/// * `buffer` - Optional buffer to store log lines for later retrieval
/// * `max_lines` - Maximum lines to keep in buffer (only used if buffer is Some)
pub fn spawn_event_logger<R>(
    app: tauri::AppHandle,
    stream: R,
    event_name: &'static str,
    buffer: Option<std::sync::Arc<std::sync::RwLock<std::collections::VecDeque<String>>>>,
    max_lines: usize,
) where
    R: Read + Send + 'static,
{
    std::thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.lines().map_while(|r| r.ok()) {
            // Store in buffer for later retrieval by frontend
            if let Some(ref buf) = buffer {
                if let Ok(mut logs) = buf.write() {
                    if logs.len() >= max_lines {
                        logs.pop_front();
                    }
                    logs.push_back(line.clone());
                }
            }
            // Emit to frontend in real-time
            let _ = app.emit(event_name, &line);
        }
    });
}

/// Gracefully stops a child process.
///
/// On Unix: sends SIGTERM and waits briefly for graceful shutdown.
/// On Windows: uses `taskkill /T /F` to kill the entire process tree.
pub fn graceful_stop(child: &mut Child, pid: u32) {
    #[cfg(unix)]
    {
        // SAFETY: libc::kill is safe to call with valid PID
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    #[cfg(windows)]
    crate::infrastructure::pid::kill_process_tree_windows(pid);

    let _ = child.wait();
}

// ============================================================================
// ERROR TYPES
// ============================================================================

/// Errors that can occur during service operations.
#[derive(Debug, Error)]
pub enum ServiceError {
    #[error("Service {0} is not installed")]
    NotInstalled(String),

    #[error("Service {0} is not running")]
    NotRunning(String),

    #[error("Service {0} is already running")]
    AlreadyRunning(String),

    #[error("Failed to spawn process: {0}")]
    SpawnFailed(String),

    #[error("Failed to stop process: {0}")]
    StopFailed(String),

    #[error("Configuration error: {0}")]
    Configuration(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

impl serde::Serialize for ServiceError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

/// Represents a running managed process.
#[derive(Debug)]
pub struct RunningProcess {
    /// Process ID.
    pub pid: u32,
    /// Service name for display/logging.
    pub name: String,
    /// When the process was started.
    pub started_at: DateTime<Utc>,
}

impl RunningProcess {
    /// Creates a new running process record.
    pub fn new(pid: u32, name: impl Into<String>) -> Self {
        Self {
            pid,
            name: name.into(),
            started_at: Utc::now(),
        }
    }

    /// Returns the uptime duration.
    pub fn uptime(&self) -> chrono::Duration {
        Utc::now() - self.started_at
    }
}

/// Trait for services that manage external processes.
///
/// Each service (PHP-FPM, Caddy, Node.js, etc.) implements this trait
/// to provide a unified interface for lifecycle management.
///
/// # Type Parameters
/// * `Config` - Configuration type needed to start the service
/// * `Status` - Status enum returned by the service
///
/// # Example
///
/// ```ignore
/// struct PhpFpmManager { ... }
///
/// impl ProcessManager for PhpFpmManager {
///     type Config = PhpFpmConfig;
///     type Status = PhpFpmStatus;
///
///     async fn start(&self, config: &Self::Config) -> Result<RunningProcess, ServiceError> {
///         // Start PHP-FPM with the given config
///     }
///
///     async fn stop(&self, process: &mut RunningProcess) -> Result<(), ServiceError> {
///         // Stop the PHP-FPM process gracefully
///     }
///
///     async fn status(&self) -> Self::Status {
///         // Return current status
///     }
/// }
/// ```
pub trait ProcessManager: Send + Sync {
    /// Configuration type for starting the service.
    type Config: Send + Sync;
    /// Status type returned by the service.
    type Status: Send + Sync;

    /// Returns the service name for logging.
    fn service_name(&self) -> &'static str;

    /// Starts the service with the given configuration.
    ///
    /// # Arguments
    /// * `config` - Service-specific configuration
    ///
    /// # Returns
    /// Information about the running process.
    async fn start(&self, config: &Self::Config) -> Result<RunningProcess, ServiceError>;

    /// Stops a running service.
    ///
    /// This should perform graceful shutdown where possible
    /// (e.g., SIGTERM before SIGKILL on Unix).
    ///
    /// # Arguments
    /// * `process` - The running process to stop
    async fn stop(&self, process: &mut RunningProcess) -> Result<(), ServiceError>;

    /// Gets the current status of the service.
    async fn status(&self) -> Self::Status;

    /// Returns true if the service is currently running.
    fn is_running(&self) -> bool;
}
