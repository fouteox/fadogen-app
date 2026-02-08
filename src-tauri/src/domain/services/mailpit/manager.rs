//! Mailpit process management.
//!
//! Handles starting and stopping the Mailpit email testing server.

use super::model::{RunningMailpit, MAILPIT_SMTP_PORT, MAILPIT_UI_PORT};
use crate::domain::services::port_check;
use crate::domain::services::process::{setup_process_logging, stop_service, PrimaryStream};
use crate::domain::services::ServiceId;
use crate::error::{AppError, Result};
use crate::infrastructure::{command::silent_cmd, paths, pid};
use log::{debug, error, info, warn};
use std::collections::VecDeque;
use std::process::Stdio;
use std::sync::Arc;
use tokio::sync::RwLock;

const SERVICE: ServiceId = ServiceId::Mailpit;

/// Starts Mailpit email server.
///
/// Mailpit captures all outgoing emails for local development testing.
/// It provides a web UI at http://127.0.0.1:8025 and SMTP on port 1025.
pub async fn start_mailpit_internal(
    app: tauri::AppHandle,
    running_mailpit: Arc<RwLock<Option<RunningMailpit>>>,
    mailpit_logs: Arc<std::sync::RwLock<VecDeque<String>>>,
) -> Result<()> {
    info!("[Mailpit] Starting server...");

    if running_mailpit.read().await.is_some() {
        error!("[Mailpit] Already running");
        return Err(AppError::ServiceAlreadyRunning("Mailpit".to_string()));
    }

    port_check::require_available(MAILPIT_SMTP_PORT, SERVICE.display_name())?;
    port_check::require_available(MAILPIT_UI_PORT, SERVICE.display_name())?;

    let mailpit_binary = paths::mailpit_binary_path()?;
    let data_dir = paths::mailpit_data_dir()?;
    debug!("[Mailpit] Binary path: {}", mailpit_binary.display());
    debug!("[Mailpit] Data directory: {}", data_dir.display());

    if !mailpit_binary.exists() {
        error!(
            "[Mailpit] Binary not found at: {}",
            mailpit_binary.display()
        );
        return Err(AppError::ServiceInitFailed(
            "Mailpit binary not found".to_string(),
        ));
    }

    std::fs::create_dir_all(&data_dir)?;

    let db_path = data_dir.join("mailpit.db");

    let mut child = silent_cmd(&mailpit_binary)
        .args([
            "--db-file",
            db_path
                .to_str()
                .ok_or_else(|| AppError::Path("Non-UTF8 Mailpit DB path".into()))?,
            "--smtp",
            &format!("127.0.0.1:{}", MAILPIT_SMTP_PORT),
            "--listen",
            &format!("127.0.0.1:{}", MAILPIT_UI_PORT),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            error!("[Mailpit] Spawn failed: {}", e);
            AppError::Io(e)
        })?;

    let pid_num = child.id();
    info!("[Mailpit] Started with PID {}", pid_num);
    if let Err(e) = pid::write_pid_file(SERVICE.as_str(), pid_num) {
        warn!("[Mailpit] Failed to write PID file: {}", e);
    }

    setup_process_logging(
        &mut child,
        app,
        SERVICE.log_event(),
        Some(mailpit_logs),
        100,
        SERVICE.display_name(),
        PrimaryStream::Stdout,
    );

    {
        let mut mailpit = running_mailpit.write().await;
        *mailpit = Some(RunningMailpit {
            child,
            pid: pid_num,
        });
    }

    info!("[Mailpit] Started successfully");
    Ok(())
}

/// Stops Mailpit (internal implementation).
pub async fn stop_mailpit_internal(running_mailpit: Arc<RwLock<Option<RunningMailpit>>>) {
    stop_service(running_mailpit, SERVICE).await;
}
