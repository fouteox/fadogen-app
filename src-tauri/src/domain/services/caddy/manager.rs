//! Caddy process management.
//!
//! Handles starting, stopping, and reloading the Caddy web server.
//! Uses std::process::Command for direct binary execution (preserves Linux capabilities).

use super::caddyfile::{generate_main_caddyfile, sanitize_hostname, write_project_caddyfile};
use super::model::RunningCaddy;
use crate::error::{AppError, Result};
use crate::infrastructure::{db, paths, pid};
use log::{debug, error, info, warn};
use sqlx::SqlitePool;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::Arc;
use tokio::sync::RwLock;

// ============================================================================
// PROCESS MANAGEMENT
// ============================================================================

/// Starts Caddy using std::process::Command.
/// This preserves file capabilities on Linux (unlike Tauri's sidecar which copies the binary).
pub async fn start_caddy_internal(running_caddy: Arc<RwLock<Option<RunningCaddy>>>) -> Result<()> {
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

    // Get paths
    let caddy_binary = paths::caddy_binary_path()?;
    let caddyfile = paths::caddyfile_path()?;
    debug!("[Caddy] Binary path: {}", caddy_binary.display());
    debug!("[Caddy] Caddyfile path: {}", caddyfile.display());

    // Verify binary exists
    if !caddy_binary.exists() {
        error!("[Caddy] Binary not found at: {}", caddy_binary.display());
        return Err(AppError::ConfigGeneration(format!(
            "Caddy binary not found at: {}",
            caddy_binary.display()
        )));
    }

    // Verify Caddyfile exists
    if !caddyfile.exists() {
        error!("[Caddy] Caddyfile not found at: {}", caddyfile.display());
        return Err(AppError::ConfigGeneration(format!(
            "Caddyfile not found at: {}",
            caddyfile.display()
        )));
    }

    // Isolate Caddy data within app directory (certificates, etc.)
    let app_data = paths::app_data_dir()?;
    let app_data_str = app_data.to_str().unwrap();

    // Spawn Caddy process
    debug!("[Caddy] Spawning process...");
    let mut child = Command::new(&caddy_binary)
        .env("XDG_DATA_HOME", app_data_str)
        .env("XDG_CONFIG_HOME", app_data_str)
        .args([
            "run",
            "--config",
            caddyfile.to_str().unwrap(),
            "--adapter",
            "caddyfile",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            error!("[Caddy] Spawn failed: {}", e);
            AppError::Io(e)
        })?;

    let pid_num = child.id();
    info!("[Caddy] Started with PID {}", pid_num);
    if let Err(e) = pid::write_pid_file("caddy", pid_num) {
        warn!("[Caddy] Failed to write PID file: {}", e);
    }

    // Spawn thread to log stderr output (Caddy logs to stderr by default)
    if let Some(stderr) = child.stderr.take() {
        std::thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(|r| r.ok()) {
                if line.contains("error") || line.contains("Error") {
                    error!("[Caddy stderr] {}", line);
                } else {
                    info!("[Caddy stderr] {}", line);
                }
            }
        });
    }

    // Spawn thread to log stdout output
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(|r| r.ok()) {
                info!("[Caddy stdout] {}", line);
            }
        });
    }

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

    if let Some(mut running) = caddy.take() {
        // Graceful stop on Unix
        #[cfg(unix)]
        unsafe {
            libc::kill(running.pid as i32, libc::SIGTERM);
            std::thread::sleep(std::time::Duration::from_millis(100));
        }

        // Windows: just kill
        #[cfg(windows)]
        let _ = running.child.kill();

        let _ = running.child.wait();
        let _ = pid::remove_pid_file("caddy");
        info!("[Caddy] Stopped successfully");
    } else {
        debug!("[Caddy] Was not running");
    }
}

/// Reloads Caddy configuration.
pub async fn reload_caddy_internal() -> Result<()> {
    info!("[Caddy] Reloading configuration...");
    let caddy_binary = paths::caddy_binary_path()?;
    let caddyfile = paths::caddyfile_path()?;
    debug!("[Caddy] Config path: {}", caddyfile.display());

    let output = Command::new(&caddy_binary)
        .args(["reload", "--config", caddyfile.to_str().unwrap()])
        .output()
        .map_err(|e| {
            error!("[Caddy] Reload failed: {}", e);
            AppError::Io(e)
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
pub async fn reload_if_running(running_caddy: &RwLock<Option<RunningCaddy>>) -> Result<()> {
    let caddy = running_caddy.read().await;
    if caddy.is_some() {
        drop(caddy);
        reload_caddy_internal().await?;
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
    pool: &SqlitePool,
    project_id: &str,
    running_caddy: Arc<RwLock<Option<RunningCaddy>>>,
) -> Result<()> {
    if reconcile_project_internal(pool, project_id).await? {
        reload_if_running(&running_caddy).await?;
    }
    Ok(())
}
