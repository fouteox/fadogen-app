//! Caddy process management.
//!
//! Handles starting, stopping, and reloading the Caddy web server.
//! Uses std::process::Command for direct binary execution (preserves Linux capabilities).

use super::caddyfile::{generate_main_caddyfile, sanitize_hostname, write_project_caddyfile};
use super::model::RunningCaddy;
use crate::domain::services::port_check;
use crate::domain::services::process::{graceful_stop, setup_process_logging, PrimaryStream};
use crate::domain::services::php;
use crate::domain::services::ServiceId;
use crate::error::{AppError, Result};
use crate::domain::projects::repository as project_repo;
use crate::domain::services::php::repository as php_repo;
use crate::infrastructure::{paths, pid};
use log::{debug, error, info, warn};
use sqlx::SqlitePool;
use std::process::{Command, Stdio};
use std::sync::Arc;
use tokio::sync::RwLock;

const SERVICE: ServiceId = ServiceId::Caddy;

// ============================================================================
// PROCESS MANAGEMENT
// ============================================================================

/// Starts Caddy using std::process::Command.
/// This preserves file capabilities on Linux (unlike Tauri's sidecar which copies the binary).
pub async fn start_caddy_internal(
    app: tauri::AppHandle,
    pool: &SqlitePool,
    running_caddy: Arc<RwLock<Option<RunningCaddy>>>,
    caddy_logs: std::sync::Arc<std::sync::RwLock<std::collections::VecDeque<String>>>,
) -> Result<()> {
    info!("[Caddy] Starting Caddy server...");

    // Check if already running
    if running_caddy.read().await.is_some() {
        error!("[Caddy] Already running");
        return Err(AppError::CaddyAlreadyRunning);
    }

    // Check if required ports are available (port 80 for HTTP)
    if let Some(user) = port_check::check_port(80)? {
        warn!(
            "[Caddy] Port 80 is already in use by {} (PID {})",
            user.process_name, user.pid
        );
        return Err(AppError::PortInUse {
            port: user.port,
            process_info: format!("{} (PID {})", user.process_name, user.pid),
        });
    }

    // Ensure directories and main Caddyfile exist
    debug!("[Caddy] Ensuring directories exist...");
    paths::ensure_dirs()?;
    let default_php_version = php_repo::get_default_php_version(pool).await?;
    let reverb_port = crate::domain::services::reverb::repository::get_config(pool)
        .await
        .ok()
        .flatten()
        .map(|c| c.port);
    let garage_s3_port = crate::domain::services::garage::repository::get_config(pool)
        .await
        .ok()
        .flatten()
        .map(|c| c.s3_port);
    let typesense_port = crate::domain::services::typesense::repository::get_config(pool)
        .await
        .ok()
        .flatten()
        .map(|c| c.port);
    generate_main_caddyfile(&default_php_version, reverb_port, garage_s3_port, typesense_port)?;

    // Reconcile all project Caddyfiles before starting
    info!("[Caddy] Reconciling project configurations...");
    reconcile_all_projects_internal(pool).await?;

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
    if let Err(e) = pid::write_pid_file(SERVICE.as_str(), pid_num) {
        warn!("[Caddy] Failed to write PID file: {}", e);
    }

    // Setup logging: stderr → frontend events, stdout → system logs
    setup_process_logging(&mut child, app, SERVICE.log_event(), Some(caddy_logs), 100, SERVICE.display_name(), PrimaryStream::Stderr);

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
        graceful_stop(&mut running.child, running.pid);
        if let Err(e) = pid::remove_pid_file(SERVICE.as_str()) {
            warn!("[Caddy] Failed to remove PID file: {}", e);
        }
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

    // Update cacert.pem with Caddy's intermediate CA (may have changed on reload)
    if let Err(e) = php::cacert::ensure_caddy_intermediate_in_cacert() {
        warn!("[Caddy] Failed to update Caddy intermediate CA in cacert: {}", e);
    }

    Ok(())
}

/// Reloads Caddy if it's currently running.
pub async fn reload_if_running(running_caddy: &RwLock<Option<RunningCaddy>>) -> Result<()> {
    if running_caddy.read().await.is_some() {
        reload_caddy_internal().await?;
    }
    Ok(())
}

// ============================================================================
// RECONCILIATION
// ============================================================================

/// Reconciles a single project: writes or removes its Caddyfile based on path validity.
/// Returns true if a change was made (file written, updated, or removed).
fn reconcile_single_project(
    project: &crate::domain::projects::Project,
    default_php_version: &str,
) -> Result<bool> {
    let path = std::path::Path::new(&project.path);

    if path.exists() {
        write_project_caddyfile(project, default_php_version)
    } else {
        // Project path doesn't exist -> remove Caddyfile if it exists
        let hostname = sanitize_hostname(&project.name);
        let projects_dir = paths::caddy_projects_dir()?;
        let caddyfile_path = projects_dir.join(format!("{}.caddy", hostname));

        if caddyfile_path.exists() {
            std::fs::remove_file(&caddyfile_path)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

/// Reconciles a single project's Caddyfile by ID. Returns true if reload needed.
pub async fn reconcile_project_internal(pool: &SqlitePool, project_id: &str) -> Result<bool> {
    let project = project_repo::get_project_by_id(pool, project_id).await?;
    let default_php_version = php_repo::get_default_php_version(pool).await?;
    reconcile_single_project(&project, &default_php_version)
}

/// Reconciles all projects and removes orphaned Caddyfiles. Returns true if reload needed.
pub async fn reconcile_all_projects_internal(pool: &SqlitePool) -> Result<bool> {
    let projects = project_repo::get_all_projects(pool).await?;
    let default_php_version = php_repo::get_default_php_version(pool).await?;
    let projects_dir = paths::caddy_projects_dir()?;

    let mut has_changes = false;
    let mut expected_files = std::collections::HashSet::new();

    // Reconcile each project using the shared logic
    for project in &projects {
        let hostname = sanitize_hostname(&project.name);
        expected_files.insert(format!("{}.caddy", hostname));

        if reconcile_single_project(project, &default_php_version)? {
            has_changes = true;
        }
    }

    // Remove orphaned .caddy files (not matching any project) and stale tunnel Caddyfiles
    // (tunnels are ephemeral and never survive a restart)
    if projects_dir.exists() {
        for entry in std::fs::read_dir(&projects_dir)? {
            let entry = entry?;
            let filename = entry.file_name().to_string_lossy().to_string();

            let is_orphan = filename.ends_with(".caddy") && !expected_files.contains(&filename);
            if is_orphan {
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

// ============================================================================
// CADDYFILE REGENERATION
// ============================================================================

/// Regenerates the main Caddyfile by fetching all service ports from their repositories.
/// Call this from any service after install/remove/config changes.
pub async fn regenerate_main_caddyfile(pool: &SqlitePool) {
    let Ok(default_php) = php_repo::get_default_php_version(pool).await else {
        log::warn!("[Caddy] Failed to get default PHP version for Caddyfile regeneration");
        return;
    };

    let reverb_port = crate::domain::services::reverb::repository::get_config(pool)
        .await
        .ok()
        .flatten()
        .map(|c| c.port);

    let garage_s3_port = crate::domain::services::garage::repository::get_config(pool)
        .await
        .ok()
        .flatten()
        .map(|c| c.s3_port);

    let typesense_port = crate::domain::services::typesense::repository::get_config(pool)
        .await
        .ok()
        .flatten()
        .map(|c| c.port);

    if let Err(e) =
        generate_main_caddyfile(&default_php, reverb_port, garage_s3_port, typesense_port)
    {
        log::warn!("[Caddy] Failed to regenerate Caddyfile: {}", e);
    }
}
