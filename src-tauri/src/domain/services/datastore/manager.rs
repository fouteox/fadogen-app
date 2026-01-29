//! Process management for datastore services.

use super::model::{RunningService, ServiceType, ServiceVersion};
use super::ports;
use crate::domain::services::port_check;
use crate::domain::services::process::graceful_stop;
use crate::error::{AppError, Result};
use crate::infrastructure::{paths, pid};
use log::{error, info};
use sqlx::SqlitePool;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio::sync::RwLock;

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
    if !ports::is_port_assignable(pool, port, Some(id)).await? {
        let all_ports = super::repository::get_all_service_ports(pool).await?;
        if let Some((conflict_id, _)) = all_ports.into_iter().find(|(sid, p)| *p == port && sid != id) {
            return Err(AppError::PortInUse {
                port,
                process_info: format!("service {}", conflict_id),
            });
        }
    }

    // Check if port is in use by external system process
    if let Some(user) = port_check::check_port(port)? {
        return Err(AppError::PortInUse {
            port,
            process_info: format!("{} (PID {})", user.process_name, user.pid),
        });
    }

    // Build command
    let data_dir = paths::service_data_dir(type_str, major)?;
    let log_dir = paths::service_log_dir(type_str, major)?;

    // Ensure directories exist
    tokio::fs::create_dir_all(&data_dir).await?;
    tokio::fs::create_dir_all(&log_dir).await?;

    let (executable, args, env_vars) =
        build_command(service_type, &binary_dir, &data_dir, &log_dir, port)?;

    // Spawn process
    let mut cmd = Command::new(&executable);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    for (key, value) in &env_vars {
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
    let mut running = running_services.write().await;
    let service = running
        .remove(id)
        .ok_or_else(|| AppError::ServiceNotRunning(id.to_string()))?;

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

    info!(
        "[{} {}] Stopped",
        service.service_type.display_name(),
        service.major
    );

    Ok(())
}

/// Stops all running services.
pub async fn stop_all_services(running_services: Arc<RwLock<HashMap<String, RunningService>>>) {
    let services: Vec<_> = {
        let mut running = running_services.write().await;
        running.drain().collect()
    };

    for (id, mut service) in services {
        info!(
            "[{} {}] Stopping (PID {})...",
            service.service_type.display_name(),
            service.major,
            service.pid
        );
        graceful_stop(&mut service.child, service.pid);

        let pid_name = format!("{}-{}", service.service_type.as_str(), service.major);
        let _ = pid::remove_pid_file(&pid_name);

        info!("[{}] Stopped", id);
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
type CommandConfig = (PathBuf, Vec<String>, Vec<(String, String)>);

/// Builds command arguments for a service type.
fn build_command(
    service_type: ServiceType,
    binary_dir: &Path,
    data_dir: &Path,
    log_dir: &Path,
    port: u16,
) -> Result<CommandConfig> {
    let executable = binary_dir.join(service_type.primary_executable());

    match service_type {
        ServiceType::MariaDB | ServiceType::MySQL => {
            let socket = data_dir.join("mysql.sock");
            Ok((
                executable,
                vec![
                    format!("--datadir={}", data_dir.display()),
                    format!("--port={}", port),
                    format!("--socket={}", socket.display()),
                    "--bind-address=127.0.0.1".to_string(),
                ],
                vec![],
            ))
        }
        ServiceType::PostgreSQL => Ok((
            executable,
            vec![
                "-D".to_string(),
                data_dir.to_string_lossy().to_string(),
                "-p".to_string(),
                port.to_string(),
                "-h".to_string(),
                "127.0.0.1".to_string(),
            ],
            vec![("LC_ALL".to_string(), "C".to_string())],
        )),
        ServiceType::Redis | ServiceType::Valkey => {
            let logfile = log_dir.join(format!("{}.log", service_type.as_str()));
            Ok((
                executable,
                vec![
                    "--port".to_string(),
                    port.to_string(),
                    "--dir".to_string(),
                    data_dir.to_string_lossy().to_string(),
                    "--bind".to_string(),
                    "127.0.0.1".to_string(),
                    "--logfile".to_string(),
                    logfile.to_string_lossy().to_string(),
                ],
                vec![],
            ))
        }
    }
}

// ============================================================================
// LOG STREAMING
// ============================================================================

/// Sets up log streaming for a service process.
/// When the process terminates (stream closes), emits a status change event.
fn setup_log_streaming(
    app: AppHandle,
    child: &mut std::process::Child,
    event_name: &str,
    service_id: String,
    service_logs: Arc<std::sync::RwLock<HashMap<String, VecDeque<String>>>>,
    running_services: Arc<RwLock<HashMap<String, RunningService>>>,
) {
    // Initialize log buffer for this service
    {
        if let Ok(mut logs) = service_logs.write() {
            logs.entry(service_id.clone()).or_insert_with(VecDeque::new);
        }
    }

    // Stream stderr
    if let Some(stderr) = child.stderr.take() {
        let app_stderr = app.clone();
        let event_name = event_name.to_string();
        let service_id_stderr = service_id.clone();
        let logs_clone = service_logs.clone();

        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(|r| r.ok()) {
                // Store in buffer
                if let Ok(mut logs) = logs_clone.write() {
                    if let Some(buffer) = logs.get_mut(&service_id_stderr) {
                        if buffer.len() >= MAX_LOG_LINES {
                            buffer.pop_front();
                        }
                        buffer.push_back(line.clone());
                    }
                }
                // Emit to frontend
                let _ = app_stderr.emit(&event_name, &line);
            }

            // Stream closed = process terminated
            // Clean up running_services via tauri::async_runtime
            let id = service_id_stderr.clone();
            tauri::async_runtime::spawn(async move {
                running_services.write().await.remove(&id);
            });

            // Emit status change event
            let _ = app_stderr.emit(
                "service:status-changed",
                serde_json::json!({
                    "id": service_id_stderr,
                    "status": "stopped"
                }),
            );
        });
    }

    // Stream stdout
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(|r| r.ok()) {
                info!("[{}] {}", service_id, line);
            }
        });
    }
}
