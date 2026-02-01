//! Mailpit process management.
//!
//! Handles starting and stopping the Mailpit email testing server.

use super::model::{RunningMailpit, MAILPIT_SMTP_PORT, MAILPIT_UI_PORT};
use crate::domain::services::port_check::{self, PortUser};
use crate::domain::services::process::{graceful_stop, setup_process_logging, PrimaryStream};
use crate::domain::services::ServiceId;
use crate::error::{AppError, Result};
use crate::infrastructure::{paths, pid};
use log::{debug, error, info, warn};
use std::collections::VecDeque;
use std::process::{Command, Stdio};
use std::sync::Arc;
use tokio::sync::RwLock;

const SERVICE: ServiceId = ServiceId::Mailpit;

/// Checks if a port is available and returns an error if occupied.
fn require_port_available(port: u16) -> Result<()> {
    if let Some(user) = port_check::check_port(port)? {
        warn!("[Mailpit] Port {} in use by {}", port, format_port_user(&user));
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

    // Check if already running
    if running_mailpit.read().await.is_some() {
        error!("[Mailpit] Already running");
        return Err(AppError::ServiceAlreadyRunning("Mailpit".to_string()));
    }

    // Verify both ports are available
    require_port_available(MAILPIT_SMTP_PORT)?;
    require_port_available(MAILPIT_UI_PORT)?;

    // Get paths
    let mailpit_binary = paths::mailpit_binary_path()?;
    let data_dir = paths::mailpit_data_dir()?;
    debug!("[Mailpit] Binary path: {}", mailpit_binary.display());
    debug!("[Mailpit] Data directory: {}", data_dir.display());

    // Verify binary exists
    if !mailpit_binary.exists() {
        error!(
            "[Mailpit] Binary not found at: {}",
            mailpit_binary.display()
        );
        return Err(AppError::ServiceInitFailed(
            "Mailpit binary not found".to_string(),
        ));
    }

    // Ensure data directory exists
    std::fs::create_dir_all(&data_dir)?;

    let db_path = data_dir.join("mailpit.db");

    // Spawn Mailpit process
    debug!("[Mailpit] Spawning process...");
    let mut child = Command::new(&mailpit_binary)
        .args([
            "--db-file",
            db_path.to_str().unwrap(),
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

    // Setup logging: stdout → frontend events (Mailpit logs to stdout)
    setup_process_logging(
        &mut child,
        app,
        SERVICE.log_event(),
        Some(mailpit_logs),
        100,
        SERVICE.display_name(),
        PrimaryStream::Stdout,
    );

    // Store running process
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
    info!("[Mailpit] Stopping server...");

    let Some(mut running) = running_mailpit.write().await.take() else {
        debug!("[Mailpit] Was not running");
        return;
    };

    graceful_stop(&mut running.child, running.pid);
    if let Err(e) = pid::remove_pid_file(SERVICE.as_str()) {
        warn!("[Mailpit] Failed to remove PID file: {}", e);
    }
    info!("[Mailpit] Stopped successfully");
}
