//! Process management utilities and traits for local services.
//!
//! Provides common functionality for managing external processes:
//! - Output logging (stdout/stderr)
//! - Graceful shutdown (SIGTERM on Unix, kill on Windows)
//! - Process lifecycle trait

use crate::domain::services::ServiceId;
use crate::infrastructure::pid;
use log::{debug, error, info, warn};
use std::io::{BufRead, BufReader, Read};
use std::process::Child;
use std::sync::Arc;
use tauri::Emitter;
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

/// Spawns a thread that emits output lines as Tauri events for frontend consumption,
/// optionally buffering them for later retrieval.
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
            if let Some(ref buf) = buffer {
                if let Ok(mut logs) = buf.write() {
                    if logs.len() >= max_lines {
                        logs.pop_front();
                    }
                    logs.push_back(line.clone());
                }
            }
            let _ = app.emit(event_name, &line);
        }
    });
}

/// Gracefully stops a child process (SIGTERM on Unix, taskkill on Windows).
pub fn graceful_stop(child: &mut Child, pid: u32) {
    #[cfg(unix)]
    {
        // SAFETY: libc::kill with a valid PID and known signal is safe.
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    #[cfg(windows)]
    crate::infrastructure::pid::kill_process_tree_windows(pid);

    let _ = child.wait();
}

/// Trait for types that wrap a running child process.
pub trait ManagedProcess {
    fn child_mut(&mut self) -> &mut Child;
    fn pid(&self) -> u32;
}

/// Stops a running service behind an `Arc<RwLock<Option<T>>>`.
pub async fn stop_service<T: ManagedProcess>(
    running: Arc<RwLock<Option<T>>>,
    service: ServiceId,
) {
    info!("[{}] Stopping server...", service.display_name());
    let Some(mut proc) = running.write().await.take() else {
        debug!("[{}] Was not running", service.display_name());
        return;
    };
    let pid = proc.pid();
    graceful_stop(proc.child_mut(), pid);
    if let Err(e) = pid::remove_pid_file(service.as_str()) {
        warn!("[{}] Failed to remove PID file: {}", service.display_name(), e);
    }
    info!("[{}] Stopped successfully", service.display_name());
}

