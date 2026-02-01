//! Garage process management.

use super::model::RunningGarage;
use super::repository;
use crate::domain::services::port_check;
use crate::domain::services::process::{graceful_stop, setup_process_logging, PrimaryStream};
use crate::domain::services::ServiceId;
use crate::error::{AppError, Result};
use crate::infrastructure::{paths, pid};
use log::{debug, error, info, warn};
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::process::{Command, Stdio};
use std::sync::Arc;
use tokio::sync::RwLock;

const SERVICE: ServiceId = ServiceId::Garage;

/// Checks if a port is available and returns an error if occupied.
fn require_port_available(port: u16) -> Result<()> {
    if let Some(user) = port_check::check_port(port)? {
        let process_info = format!("{} (PID {})", user.process_name, user.pid);
        warn!("[Garage] Port {} in use by {}", port, process_info);
        return Err(AppError::PortInUse { port: user.port, process_info });
    }
    Ok(())
}

/// Starts the Garage S3 server.
pub async fn start_garage_internal(
    app: tauri::AppHandle,
    pool: &SqlitePool,
    running_garage: Arc<RwLock<Option<RunningGarage>>>,
    garage_logs: Arc<std::sync::RwLock<VecDeque<String>>>,
) -> Result<()> {
    info!("[Garage] Starting server...");

    // Check if already running
    if running_garage.read().await.is_some() {
        error!("[Garage] Already running");
        return Err(AppError::ServiceAlreadyRunning("Garage".to_string()));
    }

    // Get config
    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound("Garage not installed".to_string()))?;

    let s3_port = config.s3_port;
    let rpc_port = s3_port + 1;
    let admin_port = s3_port + 3;

    // Verify ports are available (S3, RPC, Admin)
    require_port_available(s3_port)?;
    require_port_available(rpc_port)?;
    require_port_available(admin_port)?;

    // Get paths
    let binary_path = paths::garage_binary_path()?;
    let config_path = paths::garage_config_path()?;

    debug!("[Garage] Binary: {}", binary_path.display());
    debug!("[Garage] Config: {}", config_path.display());

    if !binary_path.exists() {
        return Err(AppError::ServiceInitFailed(format!(
            "Garage binary not found at {}",
            binary_path.display()
        )));
    }

    if !config_path.exists() {
        return Err(AppError::ServiceInitFailed(
            "Garage config not found - installation may be corrupted".to_string(),
        ));
    }

    // Spawn Garage process: garage -c config.toml server
    debug!("[Garage] Spawning process...");
    let mut child = Command::new(&binary_path)
        .args(["-c", config_path.to_str().unwrap(), "server"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            error!("[Garage] Spawn failed: {}", e);
            AppError::Io(e)
        })?;

    let pid_num = child.id();
    info!(
        "[Garage] Started with PID {} (S3: {}, RPC: {}, Admin: {})",
        pid_num, s3_port, rpc_port, admin_port
    );
    if let Err(e) = pid::write_pid_file(SERVICE.as_str(), pid_num) {
        warn!("[Garage] Failed to write PID file: {}", e);
    }

    // Setup logging: stderr → frontend events (Garage logs to stderr)
    setup_process_logging(
        &mut child,
        app,
        SERVICE.log_event(),
        Some(garage_logs),
        100,
        SERVICE.display_name(),
        PrimaryStream::Stderr,
    );

    // Store running process
    {
        let mut garage = running_garage.write().await;
        *garage = Some(RunningGarage {
            child,
            pid: pid_num,
            s3_port,
        });
    }

    info!("[Garage] Started successfully");
    Ok(())
}

/// Stops Garage (internal implementation).
pub async fn stop_garage_internal(running_garage: Arc<RwLock<Option<RunningGarage>>>) {
    info!("[Garage] Stopping server...");

    let Some(mut running) = running_garage.write().await.take() else {
        debug!("[Garage] Was not running");
        return;
    };

    graceful_stop(&mut running.child, running.pid);
    if let Err(e) = pid::remove_pid_file(SERVICE.as_str()) {
        warn!("[Garage] Failed to remove PID file: {}", e);
    }
    info!("[Garage] Stopped successfully");
}
