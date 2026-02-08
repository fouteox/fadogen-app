//! Garage process management.

use super::model::RunningGarage;
use super::repository;
use crate::domain::services::port_check;
use crate::domain::services::process::{setup_process_logging, stop_service, PrimaryStream};
use crate::domain::services::ServiceId;
use crate::error::{AppError, Result};
use crate::infrastructure::{command::silent_cmd, paths, pid};
use log::{debug, error, info, warn};
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::process::Stdio;
use std::sync::Arc;
use tokio::sync::RwLock;

const SERVICE: ServiceId = ServiceId::Garage;

/// Starts the Garage S3 server.
pub async fn start_garage_internal(
    app: tauri::AppHandle,
    pool: &SqlitePool,
    running_garage: Arc<RwLock<Option<RunningGarage>>>,
    garage_logs: Arc<std::sync::RwLock<VecDeque<String>>>,
) -> Result<()> {
    info!("[Garage] Starting server...");

    if running_garage.read().await.is_some() {
        error!("[Garage] Already running");
        return Err(AppError::ServiceAlreadyRunning("Garage".to_string()));
    }

    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound("Garage not installed".to_string()))?;

    let s3_port = config.s3_port;
    let rpc_port = s3_port + 1;
    let admin_port = s3_port + 3;

    port_check::require_available(s3_port, SERVICE.display_name())?;
    port_check::require_available(rpc_port, SERVICE.display_name())?;
    port_check::require_available(admin_port, SERVICE.display_name())?;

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

    let mut child = silent_cmd(&binary_path)
        .args([
            "-c",
            config_path
                .to_str()
                .ok_or_else(|| AppError::Path("Non-UTF8 Garage config path".into()))?,
            "server",
        ])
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

    setup_process_logging(
        &mut child,
        app,
        SERVICE.log_event(),
        Some(garage_logs),
        100,
        SERVICE.display_name(),
        PrimaryStream::Stderr,
    );

    {
        let mut garage = running_garage.write().await;
        *garage = Some(RunningGarage {
            child,
            pid: pid_num,
            port: s3_port,
        });
    }

    info!("[Garage] Started successfully");
    Ok(())
}

/// Stops Garage (internal implementation).
pub async fn stop_garage_internal(running_garage: Arc<RwLock<Option<RunningGarage>>>) {
    stop_service(running_garage, SERVICE).await;
}
