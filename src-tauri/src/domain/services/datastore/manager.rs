//! Process management for datastore services.

use super::model::{RunningService, ServiceType, ServiceVersion};
use super::ports;
use crate::domain::services::port_check;
use crate::domain::services::process::graceful_stop;
use crate::error::{AppError, Result};
use crate::infrastructure::{paths, pid};
use log::{debug, error, info};
use sqlx::SqlitePool;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio::sync::RwLock;
use tokio::time::{sleep, Instant};

/// Maximum log lines to keep per service.
const MAX_LOG_LINES: usize = 500;

/// Starts a service.
pub async fn start_service(
    app: &AppHandle,
    pool: &SqlitePool,
    service: &ServiceVersion,
    running_services: Arc<RwLock<HashMap<String, RunningService>>>,
    service_logs: Arc<std::sync::RwLock<HashMap<String, VecDeque<String>>>>,
) -> Result<()> {
    let id = &service.id;
    let service_type = service.service_type;
    let major = &service.major;
    let port = service.port;

    // Check if already running
    {
        let running = running_services.read().await;
        if running.contains_key(id) {
            return Err(AppError::ServiceAlreadyRunning(id.clone()));
        }
    }

    info!(
        "[{} {}] Starting on port {}...",
        service_type.display_name(),
        major,
        port
    );

    // Verify binary exists
    let type_str = service_type.as_str();
    let binary_dir = paths::service_binary_dir(type_str, major)?;
    let primary_exe = binary_dir.join(service_type.primary_executable());

    if !primary_exe.exists() {
        return Err(AppError::ServiceNotFound(format!(
            "{} {} binary not found at {}",
            service_type.display_name(),
            major,
            primary_exe.display()
        )));
    }

    // Check port is not assigned to another internal service
    if let Some(conflict_id) = ports::find_port_conflict(pool, port, id).await? {
        return Err(AppError::PortInUse {
            port,
            process_info: format!("service {}", conflict_id),
        });
    }

    // Check if port is in use by external system process
    if let Some(port_user) = port_check::check_port(port)? {
        let pid_name = format!("{}-{}", type_str, major);

        let orphan_detection = detect_orphan_process(&port_user, &pid_name, type_str, major);

        if let Some(detection_method) = orphan_detection {
            info!(
                "[{} {}] Found orphan process (PID {}) via {}, killing...",
                service_type.display_name(),
                major,
                port_user.pid,
                detection_method
            );
            pid::kill_process(port_user.pid);
            let _ = pid::remove_pid_file(&pid_name);

            if let Some(still_using) = port_check::check_port(port)? {
                return Err(AppError::PortInUse {
                    port,
                    process_info: format!("{} (PID {})", still_using.process_name, still_using.pid),
                });
            }

            info!(
                "[{} {}] Orphan process killed, port {} is now free",
                service_type.display_name(),
                major,
                port
            );
        } else {
            return Err(AppError::PortInUse {
                port,
                process_info: format!("{} (PID {})", port_user.process_name, port_user.pid),
            });
        }
    }

    // Build command
    let data_dir = paths::service_data_dir(type_str, major)?;
    tokio::fs::create_dir_all(&data_dir).await?;

    let config = build_command(service_type, &binary_dir, &data_dir, port);

    // Spawn process
    let mut cmd = Command::new(&config.executable);
    cmd.args(&config.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    for (key, value) in &config.env_vars {
        cmd.env(key, value);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| AppError::ServiceNotFound(format!("Failed to spawn {}: {}", id, e)))?;

    let process_pid = child.id();

    // Write PID file
    let pid_name = format!("{}-{}", type_str, major);
    if let Err(e) = pid::write_pid_file(&pid_name, process_pid) {
        error!("[{} {}] Failed to write PID file: {}", service_type.display_name(), major, e);
    }

    // Setup log streaming (also handles status change on process termination)
    let event_name = format!("service:log:{}", id);
    setup_log_streaming(
        app.clone(),
        &mut child,
        &event_name,
        id.clone(),
        service_logs,
        running_services.clone(),
    );

    // Store in running services
    {
        let mut running = running_services.write().await;
        running.insert(
            id.clone(),
            RunningService {
                child,
                pid: process_pid,
                service_type,
                major: major.clone(),
                port,
            },
        );
    }

    info!(
        "[{} {}] Started successfully (PID {})",
        service_type.display_name(),
        major,
        process_pid
    );

    Ok(())
}

/// Stops a service.
pub async fn stop_service(
    id: &str,
    running_services: Arc<RwLock<HashMap<String, RunningService>>>,
) -> Result<()> {
    let service = {
        let mut running = running_services.write().await;
        running
            .remove(id)
            .ok_or_else(|| AppError::ServiceNotRunning(id.to_string()))?
    };

    let port = service.port;

    info!(
        "[{} {}] Stopping (PID {})...",
        service.service_type.display_name(),
        service.major,
        service.pid
    );

    // Graceful stop
    let mut child = service.child;
    graceful_stop(&mut child, service.pid);

    // Remove PID file
    let pid_name = format!("{}-{}", service.service_type.as_str(), service.major);
    let _ = pid::remove_pid_file(&pid_name);

    // Wait for port to be actually released (MySQL/MariaDB can take several seconds)
    wait_for_port_release(port, std::time::Duration::from_secs(5)).await;

    info!(
        "[{} {}] Stopped",
        service.service_type.display_name(),
        service.major
    );

    Ok(())
}

/// Stops all running services in parallel.
pub async fn stop_all_services(running_services: Arc<RwLock<HashMap<String, RunningService>>>) {
    let services: Vec<_> = {
        let mut running = running_services.write().await;
        running.drain().collect()
    };

    if services.is_empty() {
        return;
    }

    // Stop all services in parallel using spawn_blocking (graceful_stop is sync)
    let stop_handles: Vec<_> = services
        .into_iter()
        .map(|(_id, mut service)| {
            tokio::task::spawn_blocking(move || {
                info!(
                    "[{} {}] Stopping (PID {})...",
                    service.service_type.display_name(),
                    service.major,
                    service.pid
                );

                graceful_stop(&mut service.child, service.pid);

                let pid_name = format!("{}-{}", service.service_type.as_str(), service.major);
                let _ = pid::remove_pid_file(&pid_name);

                info!(
                    "[{} {}] Stopped",
                    service.service_type.display_name(),
                    service.major
                );
                service.port
            })
        })
        .collect();

    // Wait for all stops to complete and collect ports
    let mut ports = Vec::with_capacity(stop_handles.len());
    for handle in stop_handles {
        if let Ok(port) = handle.await {
            ports.push(port);
        }
    }

    // Wait for all ports to be released in parallel
    let port_handles: Vec<_> = ports
        .into_iter()
        .map(|port| tokio::spawn(wait_for_port_release(port, std::time::Duration::from_secs(5))))
        .collect();

    for handle in port_handles {
        let _ = handle.await;
    }
}

/// Checks if a service is running.
pub async fn is_service_running(
    id: &str,
    running_services: Arc<RwLock<HashMap<String, RunningService>>>,
) -> bool {
    let running = running_services.read().await;
    running.contains_key(id)
}

/// Gets running service IDs.
pub async fn get_running_service_ids(
    running_services: Arc<RwLock<HashMap<String, RunningService>>>,
) -> Vec<String> {
    let running = running_services.read().await;
    running.keys().cloned().collect()
}

// ============================================================================
// COMMAND BUILDING
// ============================================================================

/// Command configuration: (executable, args, env_vars).
struct CommandConfig {
    executable: PathBuf,
    args: Vec<String>,
    env_vars: Vec<(String, String)>,
}

/// Builds command arguments for a service type.
fn build_command(
    service_type: ServiceType,
    binary_dir: &Path,
    data_dir: &Path,
    port: u16,
) -> CommandConfig {
    let executable = binary_dir.join(service_type.primary_executable());
    let data_path = data_dir.to_string_lossy().to_string();

    let (args, env_vars) = match service_type {
        ServiceType::MariaDB | ServiceType::MySQL => {
            #[allow(unused_mut)]
            let mut args = vec![
                format!("--datadir={}", data_dir.display()),
                format!("--port={}", port),
                "--bind-address=127.0.0.1".to_string(),
            ];

            // On Windows, --console forces error output to stderr instead of the error log file
            #[cfg(windows)]
            args.push("--console".to_string());

            (args, vec![])
        }
        ServiceType::PostgreSQL => (
            vec![
                "-D".to_string(),
                data_path,
                "-p".to_string(),
                port.to_string(),
                "-h".to_string(),
                "127.0.0.1".to_string(),
            ],
            vec![("LC_ALL".to_string(), "C".to_string())],
        ),
        ServiceType::Redis | ServiceType::Valkey => (
            vec![
                "--port".to_string(),
                port.to_string(),
                "--dir".to_string(),
                data_path,
                "--bind".to_string(),
                "127.0.0.1".to_string(),
            ],
            vec![],
        ),
    };

    CommandConfig {
        executable,
        args,
        env_vars,
    }
}

// ============================================================================
// LOG STREAMING
// ============================================================================

/// Sets up log streaming for a service process.
/// When the process terminates (stream closes), verifies the process is dead before emitting status change.
fn setup_log_streaming(
    app: AppHandle,
    child: &mut std::process::Child,
    event_name: &str,
    service_id: String,
    service_logs: Arc<std::sync::RwLock<HashMap<String, VecDeque<String>>>>,
    running_services: Arc<RwLock<HashMap<String, RunningService>>>,
) {
    if let Ok(mut logs) = service_logs.write() {
        logs.entry(service_id.clone()).or_default();
    }

    if let Some(stderr) = child.stderr.take() {
        let app_handle = app.clone();
        let event_name = event_name.to_string();
        let id = service_id.clone();
        let logs = service_logs.clone();

        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};

            for line in BufReader::new(stderr).lines().map_while(|r| r.ok()) {
                if let Ok(mut logs) = logs.write() {
                    if let Some(buffer) = logs.get_mut(&id) {
                        if buffer.len() >= MAX_LOG_LINES {
                            buffer.pop_front();
                        }
                        buffer.push_back(line.clone());
                    }
                }
                let _ = app_handle.emit(&event_name, &line);
            }

            handle_stream_closed(&app_handle, &id, running_services);
        });
    }

    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};
            for line in BufReader::new(stdout).lines().map_while(|r| r.ok()) {
                info!("[{}] {}", service_id, line);
            }
        });
    }
}

/// Handles stderr stream closure by verifying process termination and cleaning up.
/// Uses `try_wait()` on the Child process for reliable termination detection,
/// avoiding PID reuse issues that can occur with PID polling.
fn handle_stream_closed(
    app: &AppHandle,
    service_id: &str,
    running_services: Arc<RwLock<HashMap<String, RunningService>>>,
) {
    debug!(
        "[{}] stderr stream closed, checking process status via try_wait()...",
        service_id
    );

    let id = service_id.to_string();
    let app = app.clone();

    tauri::async_runtime::spawn(async move {
        // Small delay to let the process fully terminate if it's exiting
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        let mut services = running_services.write().await;

        let Some(service) = services.get_mut(&id) else {
            debug!("[{}] service not found in running_services, already cleaned up", id);
            return;
        };

        // Use try_wait() - the reliable way to check if a child process has terminated
        let is_terminated = match service.child.try_wait() {
            Ok(Some(status)) => {
                debug!("[{}] process terminated with status: {:?}", id, status);
                true
            }
            Ok(None) => {
                debug!("[{}] process still running, stderr was redirected", id);
                false
            }
            Err(e) => {
                error!("[{}] try_wait() failed: {}, assuming terminated", id, e);
                true
            }
        };

        if is_terminated {
            services.remove(&id);
            drop(services); // Release lock before emitting

            let _ = app.emit(
                "service:status-changed",
                serde_json::json!({
                    "id": id,
                    "status": "stopped"
                }),
            );
        }
    });
}

// ============================================================================
// PORT RELEASE
// ============================================================================

/// Checks if a port is available by attempting to bind to it.
/// More reliable than netstat-based checking which can have stale data.
fn is_port_bindable(port: u16) -> bool {
    use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};

    let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    TcpListener::bind(addr).is_ok()
}

/// Waits for a port to be released by attempting to bind to it.
/// More reliable than netstat-based checking.
async fn wait_for_port_release(port: u16, timeout: std::time::Duration) {
    let start = Instant::now();
    let poll_interval = std::time::Duration::from_millis(200);

    while start.elapsed() < timeout {
        if is_port_bindable(port) {
            debug!("[Port] Port {} released after {:?}", port, start.elapsed());
            return;
        }
        sleep(poll_interval).await;
    }

    debug!(
        "[Port] Port {} still in use after {:?}, continuing",
        port, timeout
    );
}

// ============================================================================
// ORPHAN DETECTION
// ============================================================================

/// Detects if a port user is an orphan process from a previous app session.
/// Returns the detection method if it's our orphan, None otherwise.
fn detect_orphan_process(
    port_user: &port_check::PortUser,
    pid_name: &str,
    service_type_str: &str,
    major: &str,
) -> Option<&'static str> {
    // Check via PID file match
    if pid::read_pid_file(pid_name).is_some_and(|stored_pid| stored_pid == port_user.pid) {
        return Some("PID file");
    }

    // Check via executable path (for cases where PID file is missing)
    if let Some(exe_path) = &port_user.exe_path {
        if let Ok(our_binary_dir) = paths::service_binary_dir(service_type_str, major) {
            if exe_path.starts_with(&our_binary_dir) {
                return Some("executable path");
            }
        }
    }

    None
}
