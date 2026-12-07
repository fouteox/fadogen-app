//! Caddy process management.
//!
//! Handles starting, stopping, and reloading the Caddy web server.

use super::caddyfile::{ProjectProxyTargets, generate_main_caddyfile, write_project_caddyfile};
use super::model::{CaddyServiceState, RunningCaddy};
use super::orphan;
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::services::core::port_check::{self, PortUser};
use crate::domain::services::core::process::{
    PrimaryStream, SINGLETON_READY_TIMEOUT, SingletonProcess, spawn_singleton, stop_service,
};
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::php::repository as php_repo;
use crate::domain::services::{ServiceId, php};
use crate::infra::error::InfraError;
use crate::infra::{command::silent_cmd, paths};
use crate::shared::event_emitter::EventEmitter;
use log::{debug, error, info, warn};
use sqlx::SqlitePool;
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::domain::services::core::ports::fetch_service_ports;

const SERVICE: ServiceId = ServiceId::Caddy;

/// The port Caddy always listens on: the main Caddyfile redirects HTTP for
/// every local domain.
const HTTP_PORT: u16 = 80;

/// Starts the Caddy web server.
pub async fn start_caddy_internal(
    emitter: EventEmitter,
    pool: &SqlitePool,
    caddy: &CaddyServiceState,
) -> Result<()> {
    info!("[Caddy] Starting Caddy server...");

    {
        // Held through the port read and the orphan stop: a concurrent start
        // spawns under this same guard in `spawn_singleton`, so the Caddy it
        // is bringing up is recorded before this read, never taken for an
        // orphan and stopped.
        let slot = caddy.running.write().await;
        if slot.is_some() {
            debug!("[Caddy] Already running, skipping start");
            return Ok(());
        }
        if let Some(occupant) = port_check::check_port_async(HTTP_PORT).await? {
            stop_orphan_caddy(occupant).await?;
        }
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
    super::capabilities::require_net_bind_capability(
        super::capabilities::read_net_bind_capability(&caddy_binary),
    )?;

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
        SingletonProcess {
            service: SERVICE,
            command: cmd,
            primary: PrimaryStream::Stderr,
            ready_timeout: SINGLETON_READY_TIMEOUT,
        },
        &caddy.running,
        emitter,
        caddy.logs.clone(),
        |pid| port_check::is_listening_as(HTTP_PORT, pid),
        |spawned| RunningCaddy {
            child: spawned.child,
            pid: spawned.pid,
        },
    )
    .await
}

/// How long a stopped orphan Caddy is given to let go of port 80.
const ORPHAN_RELEASE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

fn port_in_use(user: &PortUser) -> ServiceError {
    ServiceError::PortInUse {
        port: user.port,
        process_info: format!("{} (PID {})", user.process_name, user.pid),
    }
}

/// Frees port 80 from a Caddy an earlier run of the app left behind, as the
/// start of PHP-FPM stops its own orphan. No Caddy of this run is recorded
/// when this is reached, so every process serving the app's Caddyfile is an
/// orphan. An occupant the socket table names and that is not one of them is
/// foreign, and reported. One it does not name, the non dumpable Caddy of
/// Linux, is taken for the orphan when there is one, and the port read again
/// once it is stopped.
async fn stop_orphan_caddy(occupant: PortUser) -> Result<()> {
    let caddyfile = paths::caddyfile_path()?;
    let orphans = tokio::task::spawn_blocking(move || orphan::own_caddy_pids(&caddyfile))
        .await
        .unwrap_or_else(|_| Ok(Vec::new()))
        .map_err(|e| ServiceError::Infra(std::io::Error::other(e).into()))?;
    let ours = if occupant.pid == 0 {
        !orphans.is_empty()
    } else {
        orphans.contains(&occupant.pid)
    };
    if !ours {
        warn!(
            "[Caddy] Port {} is already in use by {} (PID {})",
            HTTP_PORT, occupant.process_name, occupant.pid
        );
        return Err(port_in_use(&occupant));
    }

    for orphan_pid in orphans {
        warn!(
            "[Caddy] Port {} held by the Caddy of an earlier run (PID {}), stopping it...",
            HTTP_PORT, orphan_pid
        );
        tokio::task::spawn_blocking(move || crate::infra::pid::kill_process(orphan_pid))
            .await
            .ok();
    }
    port_check::wait_until_unheld(HTTP_PORT, ORPHAN_RELEASE_TIMEOUT).await?;
    if let Some(still) = port_check::check_port_async(HTTP_PORT).await? {
        warn!(
            "[Caddy] Port {} still in use by {} (PID {}) after the orphan stopped",
            HTTP_PORT, still.process_name, still.pid
        );
        return Err(port_in_use(&still));
    }
    info!("[Caddy] Orphan stopped, port {} free", HTTP_PORT);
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

/// What one reconciliation pass needs to render every project in its own
/// mode (ADR 0025): resolved once, then each project picks the form its row
/// asks for.
async fn project_proxy_targets(pool: &SqlitePool) -> Result<ProjectProxyTargets> {
    Ok(ProjectProxyTargets {
        default_php_version: php_repo::get_default_php_version(pool).await?,
        reference_dir: paths::units_reference_dir()?,
    })
}

/// Reconciles a single project: writes or removes its Caddyfile based on path validity.
/// Returns true if a change was made (file written, updated, or removed).
fn reconcile_single_project(
    project: &crate::domain::projects::Project,
    targets: &ProjectProxyTargets,
) -> Result<bool> {
    let path = std::path::Path::new(&project.path);

    if path.exists() {
        write_project_caddyfile(project, targets)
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
    let targets = project_proxy_targets(pool).await?;
    reconcile_single_project(&project, &targets)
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
    let targets = project_proxy_targets(pool).await?;
    reconcile_all_projects_with(pool, &targets).await
}

async fn reconcile_all_projects_with(
    pool: &SqlitePool,
    targets: &ProjectProxyTargets,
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

        if reconcile_single_project(project, targets)? {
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

/// Regenerates the main Caddyfile, fetching all service ports from their
/// repositories. Call this from any service after install/remove/config
/// changes.
pub async fn regenerate_main_caddyfile(pool: &SqlitePool) -> Result<()> {
    let default_php = php_repo::get_default_php_version(pool).await?;
    let ports = fetch_service_ports(pool).await;
    generate_main_caddyfile(&default_php, ports.reverb, ports.garage_s3, ports.typesense)
}

/// Makes the Proxy local serve every project in its own mode: regenerates the
/// main Caddyfile and the project files and reloads Caddy when it is running,
/// starts it otherwise (the start path generates both anyway).
pub async fn ensure_local_proxy(
    emitter: EventEmitter,
    pool: &SqlitePool,
    caddy: &CaddyServiceState,
) -> Result<()> {
    if caddy.running.read().await.is_some() {
        regenerate_main_caddyfile(pool).await?;
        // Each project file follows its own row: `php_fastcgi` for a native
        // project, `reverse_proxy` for a switched-on container one, and no
        // file at all for a switched-off one (ADR 0025).
        reconcile_all_projects_internal(pool).await?;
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
