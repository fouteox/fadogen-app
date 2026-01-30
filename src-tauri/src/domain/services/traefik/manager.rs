//! Traefik container lifecycle management.

use log::{error, info, warn};
use std::process::{Command, Stdio};
use tauri::{AppHandle, Manager};

use crate::domain::services::port_check;
use crate::domain::services::process::spawn_event_logger;
use crate::error::{AppError, Result};
use crate::infrastructure::paths::traefik_config_dir;
use crate::AppState;

use super::config::{ensure_traefik_configs, get_compose_env, SPIN_NETWORK_NAME, TRAEFIK_CONTAINER_NAME};

/// Maximum number of Traefik log lines to keep in buffer.
const MAX_TRAEFIK_LOGS: usize = 100;

/// Starts the Traefik container.
pub async fn start_traefik(app: &AppHandle) -> Result<()> {
    info!("[Traefik] Starting container...");

    // Check if already running
    if is_traefik_running() {
        info!("[Traefik] Already running");
        let state = app.state::<AppState>();
        *state.traefik_running.write().await = true;
        return Ok(());
    }

    // Check port 80 is free
    if let Some(user) = port_check::check_port(80)? {
        return Err(AppError::PortInUse {
            port: 80,
            process_info: user.process_name,
        });
    }

    // Check port 443 is free
    if let Some(user) = port_check::check_port(443)? {
        return Err(AppError::PortInUse {
            port: 443,
            process_info: user.process_name,
        });
    }

    // Ensure config files are in place
    let compose_path = ensure_traefik_configs(app)?;

    // Get environment variables for compose
    let env_vars = get_compose_env()?;

    // Create network if it doesn't exist (ignore error if already exists)
    let _ = Command::new("docker")
        .args(["network", "create", SPIN_NETWORK_NAME])
        .output();

    // Start container with environment variables
    let output = Command::new("docker")
        .args([
            "compose",
            "-f",
            compose_path.to_str().unwrap(),
            "up",
            "-d",
        ])
        .envs(env_vars)
        .output()
        .map_err(|e| AppError::TraefikStartFailed(e.to_string()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        error!("[Traefik] Failed to start: {}", stderr);
        return Err(AppError::TraefikStartFailed(stderr.to_string()));
    }

    // Mark as running
    let state = app.state::<AppState>();
    *state.traefik_running.write().await = true;

    // Start log streaming with `docker logs -f`
    start_log_streaming(app, &state).await;

    info!("[Traefik] Container started successfully");
    Ok(())
}

/// Stops the Traefik container.
pub async fn stop_traefik(app: &AppHandle) -> Result<()> {
    info!("[Traefik] Stopping container...");

    let state = app.state::<AppState>();

    // Stop log streaming process first
    stop_log_streaming(&state).await;

    let compose_path = traefik_config_dir()?.join("compose.traefik.yaml");

    // If compose file doesn't exist, container might not be managed by us
    if !compose_path.exists() {
        // Try to stop by container name directly
        let _ = Command::new("docker")
            .args(["stop", TRAEFIK_CONTAINER_NAME])
            .output();
        let _ = Command::new("docker")
            .args(["rm", TRAEFIK_CONTAINER_NAME])
            .output();
    } else {
        // Get environment variables for compose
        let env_vars = get_compose_env().unwrap_or_default();

        let output = Command::new("docker")
            .args([
                "compose",
                "-f",
                compose_path.to_str().unwrap(),
                "down",
            ])
            .envs(env_vars)
            .output()
            .map_err(|e| AppError::TraefikStopFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            error!("[Traefik] Failed to stop: {}", stderr);
        }
    }

    // Mark as stopped
    *state.traefik_running.write().await = false;

    info!("[Traefik] Container stopped");
    Ok(())
}

/// Checks if the Traefik container is running.
pub fn is_traefik_running() -> bool {
    Command::new("docker")
        .args([
            "ps",
            "--filter",
            &format!("name={}", TRAEFIK_CONTAINER_NAME),
            "--format",
            "{{.Names}}",
        ])
        .output()
        .map(|o| {
            let stdout = String::from_utf8_lossy(&o.stdout);
            stdout.trim() == TRAEFIK_CONTAINER_NAME
        })
        .unwrap_or(false)
}

/// Starts streaming logs from the Traefik container.
async fn start_log_streaming(app: &AppHandle, state: &tauri::State<'_, AppState>) {
    info!("[Traefik] Starting log streaming...");

    // Spawn `docker logs -f` process
    match Command::new("docker")
        .args(["logs", "-f", "--tail", "100", TRAEFIK_CONTAINER_NAME])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(mut child) => {
            // Stream stderr (Traefik logs go there) to frontend
            if let Some(stderr) = child.stderr.take() {
                spawn_event_logger(
                    app.clone(),
                    stderr,
                    "traefik:log",
                    Some(state.traefik_logs.clone()),
                    MAX_TRAEFIK_LOGS,
                );
            }

            // Also stream stdout in case some logs go there
            if let Some(stdout) = child.stdout.take() {
                spawn_event_logger(
                    app.clone(),
                    stdout,
                    "traefik:log",
                    Some(state.traefik_logs.clone()),
                    MAX_TRAEFIK_LOGS,
                );
            }

            // Store the process handle
            *state.traefik_log_process.write().await = Some(child);
            info!("[Traefik] Log streaming started");
        }
        Err(e) => {
            warn!("[Traefik] Failed to start log streaming: {}", e);
        }
    }
}

/// Stops the log streaming process.
async fn stop_log_streaming(state: &tauri::State<'_, AppState>) {
    let mut process_guard = state.traefik_log_process.write().await;
    if let Some(mut child) = process_guard.take() {
        info!("[Traefik] Stopping log streaming...");
        let _ = child.kill();
        let _ = child.wait();
        info!("[Traefik] Log streaming stopped");
    }
}
