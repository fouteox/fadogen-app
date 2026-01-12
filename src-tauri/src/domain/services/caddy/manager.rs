//! Caddy process management.
//!
//! Handles starting, stopping, and reloading the Caddy web server.

use super::caddyfile::{generate_main_caddyfile, sanitize_hostname, write_project_caddyfile};
use super::model::RunningCaddy;
use crate::error::{AppError, Result};
use crate::infrastructure::{db, paths, pid};
use log::{debug, error, info};
use sqlx::SqlitePool;
use std::sync::Arc;
use tauri::AppHandle;
use tauri_plugin_shell::process::CommandEvent;
use tauri_plugin_shell::ShellExt;
use tokio::sync::RwLock;

// ============================================================================
// PROCESS MANAGEMENT
// ============================================================================

/// Starts Caddy (internal implementation).
pub async fn start_caddy_internal(
    app: &AppHandle,
    running_caddy: Arc<RwLock<Option<RunningCaddy>>>,
) -> Result<()> {
    info!("[Caddy] Starting Caddy server...");

    // Check if already running
    {
        let caddy = running_caddy.read().await;
        if caddy.is_some() {
            error!("[Caddy] Already running");
            return Err(AppError::CaddyAlreadyRunning);
        }
    }

    // Ensure directories and main Caddyfile exist
    debug!("[Caddy] Ensuring directories exist...");
    paths::ensure_dirs()?;
    generate_main_caddyfile()?;

    // Get Caddyfile path
    let caddyfile = paths::caddyfile_path()?;
    debug!("[Caddy] Caddyfile path: {}", caddyfile.display());

    // Verify Caddyfile exists
    if !caddyfile.exists() {
        error!("[Caddy] Caddyfile not found at: {}", caddyfile.display());
        return Err(AppError::ConfigGeneration(format!(
            "Caddyfile not found at: {}",
            caddyfile.display()
        )));
    }

    // Spawn Caddy
    debug!("[Caddy] Creating sidecar...");
    let sidecar = app.shell().sidecar("caddy").map_err(|e| {
        error!("[Caddy] Sidecar not found: {}", e);
        AppError::ConfigGeneration(format!("Caddy sidecar not found: {}", e))
    })?;

    // Isolate Caddy data within app directory (certificates, etc.)
    let app_data = paths::app_data_dir()?;
    let app_data_str = app_data.to_str().unwrap();

    debug!(
        "[Caddy] Spawning Caddy process with config: {}",
        caddyfile.display()
    );
    let (mut rx, child) = sidecar
        .env("XDG_DATA_HOME", app_data_str)
        .env("XDG_CONFIG_HOME", app_data_str)
        .args([
            "run",
            "--config",
            caddyfile.to_str().unwrap(),
            "--adapter",
            "caddyfile",
        ])
        .spawn()
        .map_err(|e| {
            error!("[Caddy] Spawn failed: {}", e);
            AppError::ConfigGeneration(format!("Caddy spawn failed: {}", e))
        })?;

    let pid_num = child.pid();
    info!("[Caddy] Started with PID {}", pid_num);
    let _ = pid::write_pid_file("caddy", pid_num);

    // Spawn task to log Caddy output
    tauri::async_runtime::spawn(async move {
        while let Some(event) = rx.recv().await {
            match event {
                CommandEvent::Stdout(line) => {
                    info!("[Caddy stdout] {}", String::from_utf8_lossy(&line));
                }
                CommandEvent::Stderr(line) => {
                    let msg = String::from_utf8_lossy(&line);
                    // Caddy logs to stderr by default, so use info for normal logs
                    if msg.contains("error") || msg.contains("Error") {
                        error!("[Caddy stderr] {}", msg);
                    } else {
                        info!("[Caddy stderr] {}", msg);
                    }
                }
                CommandEvent::Terminated(status) => {
                    info!("[Caddy] Process terminated with status: {:?}", status);
                }
                _ => {}
            }
        }
    });

    // Store running process
    {
        let mut caddy = running_caddy.write().await;
        *caddy = Some(RunningCaddy {
            child,
            pid: pid_num,
        });
    }

    info!("[Caddy] Started successfully");
    Ok(())
}

/// Stops Caddy (internal implementation).
pub async fn stop_caddy_internal(running_caddy: Arc<RwLock<Option<RunningCaddy>>>) {
    info!("[Caddy] Stopping Caddy server...");
    let mut caddy = running_caddy.write().await;

    if let Some(running) = caddy.take() {
        let _ = running.child.kill();
        let _ = pid::remove_pid_file("caddy");
        info!("[Caddy] Stopped successfully");
    } else {
        debug!("[Caddy] Was not running");
    }
}

/// Reloads Caddy configuration.
pub async fn reload_caddy_internal(app: &AppHandle) -> Result<()> {
    info!("[Caddy] Reloading configuration...");
    let caddyfile = paths::caddyfile_path()?;
    debug!("[Caddy] Config path: {}", caddyfile.display());

    let output = app
        .shell()
        .sidecar("caddy")
        .map_err(|e| {
            error!("[Caddy] Reload sidecar error: {}", e);
            AppError::ConfigGeneration(format!("Caddy sidecar: {}", e))
        })?
        .args(["reload", "--config", caddyfile.to_str().unwrap()])
        .output()
        .await
        .map_err(|e| {
            error!("[Caddy] Reload failed: {}", e);
            AppError::Io(std::io::Error::other(e))
        })?;

    if !output.stdout.is_empty() {
        debug!(
            "[Caddy] Reload stdout: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
    if !output.stderr.is_empty() {
        debug!(
            "[Caddy] Reload stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    info!("[Caddy] Reloaded successfully");
    Ok(())
}

/// Reloads Caddy if it's currently running.
pub async fn reload_if_running(
    app: &AppHandle,
    running_caddy: &RwLock<Option<RunningCaddy>>,
) -> Result<()> {
    let caddy = running_caddy.read().await;
    if caddy.is_some() {
        drop(caddy);
        reload_caddy_internal(app).await?;
    }
    Ok(())
}

// ============================================================================
// RECONCILIATION
// ============================================================================

/// Reconciles a single project's Caddyfile. Returns true if reload needed.
pub async fn reconcile_project_internal(pool: &SqlitePool, project_id: &str) -> Result<bool> {
    let project = db::get_project_by_id(pool, project_id).await?;

    // Check if project path exists
    if !std::path::Path::new(&project.path).exists() {
        super::caddyfile::remove_project_caddyfile(&project.name)?;
        return Ok(true);
    }

    write_project_caddyfile(&project)
}

/// Reconciles all projects and removes orphaned Caddyfiles. Returns true if reload needed.
pub async fn reconcile_all_projects_internal(pool: &SqlitePool) -> Result<bool> {
    let projects = db::get_all_projects(pool).await?;
    let projects_dir = paths::caddy_projects_dir()?;

    let mut has_changes = false;

    // Generate/update Caddyfiles for existing projects
    let mut expected_files = std::collections::HashSet::new();
    for project in &projects {
        if std::path::Path::new(&project.path).exists() {
            let hostname = sanitize_hostname(&project.name);
            expected_files.insert(format!("{}.caddy", hostname));

            if write_project_caddyfile(project)? {
                has_changes = true;
            }
        }
    }

    // Remove orphaned .caddy files
    if projects_dir.exists() {
        for entry in std::fs::read_dir(&projects_dir)? {
            let entry = entry?;
            let filename = entry.file_name().to_string_lossy().to_string();

            if filename.ends_with(".caddy") && !expected_files.contains(&filename) {
                std::fs::remove_file(entry.path())?;
                has_changes = true;
            }
        }
    }

    Ok(has_changes)
}

/// Reconciles a project and reloads Caddy if running.
/// This is a convenience function for use from projects module.
pub async fn reconcile_and_reload_project(
    app: &AppHandle,
    pool: &SqlitePool,
    project_id: &str,
    running_caddy: Arc<RwLock<Option<RunningCaddy>>>,
) -> Result<()> {
    if reconcile_project_internal(pool, project_id).await? {
        reload_if_running(app, &running_caddy).await?;
    }
    Ok(())
}
