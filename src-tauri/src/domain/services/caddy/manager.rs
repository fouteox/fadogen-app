//! Caddy process management.
//!
//! Handles starting, stopping, and reloading the Caddy web server.

use super::caddyfile::{ProjectProxyTarget, generate_main_caddyfile, write_project_caddyfile};
use super::model::{CaddyServiceState, RunningCaddy};
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::services::core::port_check;
use crate::domain::services::core::process::{PrimaryStream, spawn_singleton, stop_service};
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::mode::get_current_mode;
use crate::domain::services::php::repository as php_repo;
use crate::domain::services::{ServiceId, php};
use crate::domain::settings::DevMode;
use crate::infra::error::InfraError;
use crate::infra::{command::silent_cmd, paths};
use crate::shared::event_emitter::EventEmitter;
use log::{debug, error, info, warn};
use sqlx::SqlitePool;
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::domain::services::core::ports::fetch_service_ports;

const SERVICE: ServiceId = ServiceId::Caddy;

/// Starts the Caddy web server.
pub async fn start_caddy_internal(
    emitter: EventEmitter,
    pool: &SqlitePool,
    caddy: &CaddyServiceState,
) -> Result<()> {
    info!("[Caddy] Starting Caddy server...");

    if caddy.running.read().await.is_some() {
        debug!("[Caddy] Already running, skipping start");
        return Ok(());
    }

    if let Some(user) = port_check::check_port(80)? {
        warn!(
            "[Caddy] Port 80 is already in use by {} (PID {})",
            user.process_name, user.pid
        );
        return Err(ServiceError::PortInUse {
            port: user.port,
            process_info: format!("{} (PID {})", user.process_name, user.pid),
        });
    }

    paths::ensure_dirs()?;
    regenerate_main_caddyfile(pool).await?;

    // Both modes import the project Caddyfiles; the reconciliation writes
    // the content the current mode wants (PHP-FPM or the project pods).
    info!("[Caddy] Reconciling project configurations...");
    reconcile_all_projects_internal(pool).await?;

    let caddy_binary = paths::caddy_binary_path()?;
    let caddyfile = paths::caddyfile_path()?;
    debug!("[Caddy] Binary path: {}", caddy_binary.display());
    debug!("[Caddy] Caddyfile path: {}", caddyfile.display());

    if !caddy_binary.exists() {
        error!("[Caddy] Binary not found at: {}", caddy_binary.display());
        return Err(ServiceError::ConfigGeneration(format!(
            "Caddy binary not found at: {}",
            caddy_binary.display()
        )));
    }

    #[cfg(target_os = "linux")]
    if !super::capabilities::has_net_bind_capability(&caddy_binary) {
        return Err(ServiceError::ConfigGeneration(
            "Caddy requires port-binding capability. Complete PKI setup first.".into(),
        ));
    }

    if !caddyfile.exists() {
        error!("[Caddy] Caddyfile not found at: {}", caddyfile.display());
        return Err(ServiceError::ConfigGeneration(format!(
            "Caddyfile not found at: {}",
            caddyfile.display()
        )));
    }

    let app_data = paths::app_data_dir()?;
    let app_data_str = app_data
        .to_str()
        .ok_or_else(|| InfraError::Path("Non-UTF8 app data path".into()))?;
    let caddyfile_str = caddyfile
        .to_str()
        .ok_or_else(|| InfraError::Path("Non-UTF8 Caddyfile path".into()))?;

    let mut cmd = silent_cmd(&caddy_binary);
    cmd.env("XDG_DATA_HOME", app_data_str)
        .env("XDG_CONFIG_HOME", app_data_str)
        .args(["run", "--config", caddyfile_str, "--adapter", "caddyfile"]);

    spawn_singleton(
        SERVICE,
        &caddy.running,
        cmd,
        emitter,
        caddy.logs.clone(),
        PrimaryStream::Stderr,
        |spawned| RunningCaddy {
            child: spawned.child,
            pid: spawned.pid,
        },
    )
    .await?;

    info!("[Caddy] Started successfully");
    Ok(())
}

/// Stops Caddy (internal implementation).
pub async fn stop_caddy_internal(running_caddy: Arc<RwLock<Option<RunningCaddy>>>) {
    stop_service(running_caddy, SERVICE).await;
}

/// Reloads Caddy configuration.
pub async fn reload_caddy_internal() -> Result<()> {
    info!("[Caddy] Reloading configuration...");
    let caddy_binary = paths::caddy_binary_path()?;
    let caddyfile = paths::caddyfile_path()?;
    debug!("[Caddy] Config path: {}", caddyfile.display());

    let output = silent_cmd(&caddy_binary)
        .args([
            "reload",
            "--config",
            caddyfile
                .to_str()
                .ok_or_else(|| InfraError::Path("Non-UTF8 Caddyfile path".into()))?,
        ])
        .output()
        .map_err(|e| {
            error!("[Caddy] Reload failed: {}", e);
            InfraError::Io(e)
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

    // A non-zero exit means Caddy rejected the new config (or the admin API was
    // unreachable): the running server kept its old config. Surface it so callers
    // that gate on a successful apply (tunnel config, sharing password) don't
    // commit state the live server never picked up.
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        error!("[Caddy] Reload failed: {}", stderr.trim());
        return Err(ServiceError::ConfigGeneration(format!(
            "Caddy reload failed: {}",
            stderr.trim()
        )));
    }

    info!("[Caddy] Reloaded successfully");

    // Update cacert.pem with Caddy's intermediate CA (may have changed on reload)
    if let Err(e) = php::cacert::ensure_caddy_intermediate_in_cacert() {
        warn!(
            "[Caddy] Failed to update Caddy intermediate CA in cacert: {}",
            e
        );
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

/// The project proxy target `mode` wants: PHP-FPM in Native mode, the
/// project pods in Container mode (where the default PHP version is not
/// needed and not read).
async fn project_proxy_target_for(pool: &SqlitePool, mode: DevMode) -> Result<ProjectProxyTarget> {
    match mode {
        DevMode::Native => Ok(ProjectProxyTarget::Fpm {
            default_php_version: php_repo::get_default_php_version(pool).await?,
        }),
        DevMode::Container => Ok(ProjectProxyTarget::Pod {
            reference_dir: paths::units_reference_dir()?,
        }),
    }
}

/// [`project_proxy_target_for`] the persisted mode. The read is strict: a
/// transient settings failure must not silently render the projects for the
/// wrong mode.
async fn project_proxy_target(pool: &SqlitePool) -> Result<ProjectProxyTarget> {
    let mode = crate::domain::settings::repository::get_dev_mode(pool)
        .await
        .map_err(|e| ServiceError::InitFailed(format!("unreadable dev mode: {e}")))?;
    project_proxy_target_for(pool, mode).await
}

/// Reconciles a single project: writes or removes its Caddyfile based on path validity.
/// Returns true if a change was made (file written, updated, or removed).
fn reconcile_single_project(
    project: &crate::domain::projects::Project,
    target: &ProjectProxyTarget,
) -> Result<bool> {
    let path = std::path::Path::new(&project.path);

    if path.exists() {
        write_project_caddyfile(project, target)
    } else {
        let hostname = super::caddyfile::project_hostname_slug(project);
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
    let project = SqliteProjectRepository::new(pool.clone())
        .get_by_id(project_id)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let target = project_proxy_target(pool).await?;
    reconcile_single_project(&project, &target)
}

/// Reconciles all projects and removes orphaned Caddyfiles. Returns true if reload needed.
/// Returns true if a project-directory entry should be deleted as an orphan.
///
/// Only stale `*.caddy` project files qualify. Tunnel Caddyfiles
/// (`*-tunnel.caddy`) have their own lifecycle (write/remove_tunnel_caddyfile)
/// and are never in `expected_files`, so they must be excluded here or an active
/// tunnel would be deleted.
fn is_orphan_caddyfile(filename: &str, expected_files: &std::collections::HashSet<String>) -> bool {
    filename.ends_with(".caddy")
        && !filename.ends_with("-tunnel.caddy")
        && !expected_files.contains(filename)
}

pub async fn reconcile_all_projects_internal(pool: &SqlitePool) -> Result<bool> {
    let target = project_proxy_target(pool).await?;
    reconcile_all_projects_with(pool, &target).await
}

/// [`reconcile_all_projects_internal`] for an explicit mode: the switch path
/// passes the mode it is applying, never a re-read of the settings.
pub async fn reconcile_all_projects_for(pool: &SqlitePool, mode: DevMode) -> Result<bool> {
    let target = project_proxy_target_for(pool, mode).await?;
    reconcile_all_projects_with(pool, &target).await
}

async fn reconcile_all_projects_with(
    pool: &SqlitePool,
    target: &ProjectProxyTarget,
) -> Result<bool> {
    let projects = SqliteProjectRepository::new(pool.clone())
        .get_all()
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let projects_dir = paths::caddy_projects_dir()?;

    let mut has_changes = false;
    let mut expected_files = std::collections::HashSet::new();

    for project in &projects {
        let hostname = super::caddyfile::project_hostname_slug(project);
        expected_files.insert(format!("{}.caddy", hostname));

        if reconcile_single_project(project, target)? {
            has_changes = true;
        }
    }

    if projects_dir.exists() {
        for entry in std::fs::read_dir(&projects_dir)? {
            let entry = entry?;
            let filename = entry.file_name().to_string_lossy().to_string();

            if is_orphan_caddyfile(&filename, &expected_files) {
                std::fs::remove_file(entry.path())?;
                has_changes = true;
            }
        }
    }

    Ok(has_changes)
}

/// Reconciles a project's Caddyfile and reloads Caddy if running.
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

/// Regenerates the main Caddyfile and reloads Caddy if running.
pub async fn regenerate_and_reload(
    pool: &SqlitePool,
    running: &RwLock<Option<RunningCaddy>>,
) -> Result<()> {
    regenerate_main_caddyfile(pool).await?;
    reload_if_running(running).await
}

/// Regenerates the main Caddyfile for the current mode, fetching all service
/// ports from their repositories. Call this from any service after
/// install/remove/config changes. Returns the mode it was generated for.
pub async fn regenerate_main_caddyfile(pool: &SqlitePool) -> Result<DevMode> {
    let mode = get_current_mode(pool).await;
    regenerate_main_caddyfile_for(pool, mode).await?;
    Ok(mode)
}

/// Regenerates the main Caddyfile for `mode`, fetching all service ports from
/// their repositories.
pub async fn regenerate_main_caddyfile_for(pool: &SqlitePool, mode: DevMode) -> Result<()> {
    let default_php = php_repo::get_default_php_version(pool).await?;
    let ports = fetch_service_ports(pool).await;
    generate_main_caddyfile(
        mode,
        &default_php,
        ports.reverb,
        ports.garage_s3,
        ports.typesense,
    )
}

/// Makes the Proxy local serve `mode`: regenerates the main Caddyfile and
/// reloads Caddy when it is running, starts it otherwise (the start path
/// generates the Caddyfile for the persisted mode, which the switch wrote
/// before calling this).
pub async fn ensure_local_proxy(
    mode: DevMode,
    emitter: EventEmitter,
    pool: &SqlitePool,
    caddy: &CaddyServiceState,
) -> Result<()> {
    if caddy.running.read().await.is_some() {
        regenerate_main_caddyfile_for(pool, mode).await?;
        // The project Caddyfiles must follow the mode too: their blocks
        // target PHP-FPM in Native mode, the project pods in Container mode.
        // The requested mode drives them, never a re-read of the settings.
        reconcile_all_projects_for(pool, mode).await?;
        return reload_caddy_internal().await;
    }
    start_caddy_internal(emitter, pool, caddy).await
}

#[cfg(test)]
mod tests {
    use super::is_orphan_caddyfile;
    use std::collections::HashSet;

    #[test]
    fn tunnel_caddyfiles_are_never_orphans() {
        let mut expected = HashSet::new();
        expected.insert("myapp.caddy".to_string());

        // An active tunnel file for a live project is absent from expected_files
        // but must NOT be swept as an orphan (regression: it used to be deleted).
        assert!(!is_orphan_caddyfile("myapp-tunnel.caddy", &expected));
        // The live project file is kept.
        assert!(!is_orphan_caddyfile("myapp.caddy", &expected));
        // A genuinely stale project file is still an orphan.
        assert!(is_orphan_caddyfile("removed.caddy", &expected));
        // Non-caddy files are ignored.
        assert!(!is_orphan_caddyfile("notes.txt", &expected));
    }
}
