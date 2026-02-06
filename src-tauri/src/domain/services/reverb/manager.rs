//! Reverb process management.

use super::model::RunningReverb;
use super::repository;
use crate::domain::services::port_check;
use crate::domain::services::process::{setup_process_logging, stop_service, PrimaryStream};
use crate::domain::services::ServiceId;
use crate::error::{AppError, Result};
use crate::infrastructure::{paths, pid};
use log::{debug, error, info, warn};
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::process::Stdio;
use std::sync::Arc;
use tokio::sync::RwLock;

const SERVICE: ServiceId = ServiceId::Reverb;

/// Starts the Reverb WebSocket server.
pub async fn start_reverb_internal(
    app: tauri::AppHandle,
    pool: &SqlitePool,
    running_reverb: Arc<RwLock<Option<RunningReverb>>>,
    reverb_logs: Arc<std::sync::RwLock<VecDeque<String>>>,
) -> Result<()> {
    info!("[Reverb] Starting server...");

    // Check if already running
    if running_reverb.read().await.is_some() {
        error!("[Reverb] Already running");
        return Err(AppError::ServiceAlreadyRunning("Reverb".to_string()));
    }

    // Get config
    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound("Reverb not installed".to_string()))?;

    let port = config.port;

    // Verify port is available
    port_check::require_available(port, SERVICE.display_name())?;

    // Get paths
    let reverb_dir = paths::reverb_binary_dir()?;
    debug!("[Reverb] Binary dir: {}", reverb_dir.display());

    // Get default PHP version for artisan command
    let default_php = crate::domain::services::php::repository::get_default_php_version(pool).await?;
    let php_binary = paths::php_binary_path(&default_php, "cli")?;

    if !php_binary.exists() {
        return Err(AppError::ServiceInitFailed(format!(
            "PHP {} CLI binary not found",
            default_php
        )));
    }

    // Verify artisan exists
    let artisan_path = reverb_dir.join("artisan");
    if !artisan_path.exists() {
        return Err(AppError::ServiceInitFailed(
            "Reverb artisan not found - installation may be corrupted".to_string(),
        ));
    }

    // Spawn Reverb process: php artisan reverb:start --host=127.0.0.1 --port={port}
    debug!("[Reverb] Spawning process...");
    let mut child = paths::php_command(&default_php)?
        .current_dir(&reverb_dir)
        .args([
            "artisan",
            "reverb:start",
            "--host=127.0.0.1",
            &format!("--port={}", port),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            error!("[Reverb] Spawn failed: {}", e);
            AppError::Io(e)
        })?;

    let pid_num = child.id();
    info!("[Reverb] Started with PID {} on port {}", pid_num, port);
    if let Err(e) = pid::write_pid_file(SERVICE.as_str(), pid_num) {
        warn!("[Reverb] Failed to write PID file: {}", e);
    }

    // Setup logging: stdout → frontend events (Laravel artisan logs to stdout)
    setup_process_logging(
        &mut child,
        app,
        SERVICE.log_event(),
        Some(reverb_logs),
        100,
        SERVICE.display_name(),
        PrimaryStream::Stdout,
    );

    // Store running process
    {
        let mut reverb = running_reverb.write().await;
        *reverb = Some(RunningReverb {
            child,
            pid: pid_num,
            port,
        });
    }

    info!("[Reverb] Started successfully");
    Ok(())
}

/// Stops Reverb (internal implementation).
pub async fn stop_reverb_internal(running_reverb: Arc<RwLock<Option<RunningReverb>>>) {
    stop_service(running_reverb, SERVICE).await;
}
