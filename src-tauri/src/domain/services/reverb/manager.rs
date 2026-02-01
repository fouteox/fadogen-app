//! Reverb process management.

use super::model::RunningReverb;
use super::repository;
use crate::domain::services::port_check::{self, PortUser};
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

const SERVICE: ServiceId = ServiceId::Reverb;

/// Checks if a port is available and returns an error if occupied.
fn require_port_available(port: u16) -> Result<()> {
    if let Some(user) = port_check::check_port(port)? {
        warn!("[Reverb] Port {} in use by {}", port, format_port_user(&user));
        return Err(AppError::PortInUse {
            port: user.port,
            process_info: format_port_user(&user),
        });
    }
    Ok(())
}

fn format_port_user(user: &PortUser) -> String {
    format!("{} (PID {})", user.process_name, user.pid)
}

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
    require_port_available(port)?;

    // Get paths
    let reverb_dir = paths::reverb_binary_dir()?;
    debug!("[Reverb] Binary dir: {}", reverb_dir.display());

    // Get default PHP version for artisan command
    let default_php = crate::infrastructure::db::get_default_php_version(pool).await?;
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
    let mut child = Command::new(&php_binary)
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
    info!("[Reverb] Stopping server...");

    let Some(mut running) = running_reverb.write().await.take() else {
        debug!("[Reverb] Was not running");
        return;
    };

    graceful_stop(&mut running.child, running.pid);
    if let Err(e) = pid::remove_pid_file(SERVICE.as_str()) {
        warn!("[Reverb] Failed to remove PID file: {}", e);
    }
    info!("[Reverb] Stopped successfully");
}
