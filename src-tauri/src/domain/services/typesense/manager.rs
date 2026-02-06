//! Typesense process management.

use super::model::{RunningTypesense, TYPESENSE_API_KEY};
use super::repository;
use crate::domain::services::port_check;
use crate::domain::services::process::{setup_process_logging, stop_service, PrimaryStream};
use crate::domain::services::ServiceId;
use crate::error::{AppError, Result};
use crate::infrastructure::{paths, pid};
use log::{debug, error, info, warn};
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::process::{Command, Stdio};
use std::sync::Arc;
use tokio::sync::RwLock;

const SERVICE: ServiceId = ServiceId::Typesense;

/// Starts the Typesense search server.
pub async fn start_typesense_internal(
    app: tauri::AppHandle,
    pool: &SqlitePool,
    running_typesense: Arc<RwLock<Option<RunningTypesense>>>,
    typesense_logs: Arc<std::sync::RwLock<VecDeque<String>>>,
) -> Result<()> {
    info!("[Typesense] Starting server...");

    // Check if already running
    if running_typesense.read().await.is_some() {
        error!("[Typesense] Already running");
        return Err(AppError::ServiceAlreadyRunning("Typesense".to_string()));
    }

    // Get config
    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound("Typesense not installed".to_string()))?;

    let port = config.port;

    // Verify port is available
    port_check::require_available(port, SERVICE.display_name())?;

    // Get paths
    let binary_path = paths::typesense_binary_path()?;
    let data_dir = paths::typesense_data_dir()?;

    debug!("[Typesense] Binary: {}", binary_path.display());
    debug!("[Typesense] Data dir: {}", data_dir.display());

    if !binary_path.exists() {
        return Err(AppError::ServiceInitFailed(format!(
            "Typesense binary not found at {}",
            binary_path.display()
        )));
    }

    // Ensure data directory exists
    std::fs::create_dir_all(&data_dir)?;

    // Spawn Typesense process
    debug!("[Typesense] Spawning process...");
    let mut child = Command::new(&binary_path)
        .args([
            &format!("--data-dir={}", data_dir.display()),
            &format!("--api-key={}", TYPESENSE_API_KEY),
            &format!("--listen-port={}", port),
            "--enable-cors",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            error!("[Typesense] Spawn failed: {}", e);
            AppError::Io(e)
        })?;

    let pid_num = child.id();
    info!("[Typesense] Started with PID {} (Port: {})", pid_num, port);
    if let Err(e) = pid::write_pid_file(SERVICE.as_str(), pid_num) {
        warn!("[Typesense] Failed to write PID file: {}", e);
    }

    // Setup logging: stderr → frontend events (Typesense logs to stderr)
    setup_process_logging(
        &mut child,
        app,
        SERVICE.log_event(),
        Some(typesense_logs),
        100,
        SERVICE.display_name(),
        PrimaryStream::Stderr,
    );

    // Store running process
    {
        let mut typesense = running_typesense.write().await;
        *typesense = Some(RunningTypesense {
            child,
            pid: pid_num,
            port,
        });
    }

    info!("[Typesense] Started successfully");
    Ok(())
}

/// Stops Typesense (internal implementation).
pub async fn stop_typesense_internal(running_typesense: Arc<RwLock<Option<RunningTypesense>>>) {
    stop_service(running_typesense, SERVICE).await;
}
