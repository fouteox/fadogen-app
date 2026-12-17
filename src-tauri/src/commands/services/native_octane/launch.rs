use super::*;
use crate::domain::services::cloudflared::model::RunningTunnel;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// The launch of a project's server: the paths of its version, and its
/// ports, allocated at the first native start and kept for life.
async fn native_octane_launch(
    state: &AppState,
    project: &Project,
    version: &str,
) -> ServiceResult<OctaneLaunch> {
    let (port, admin_port) =
        ensure_octane_ports(&SqliteProjectRepository::new(state.db.clone()), &project.id)
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    launch_for_ports(project, version, port, admin_port)
}

fn launch_for_ports(
    project: &Project,
    version: &str,
    port: u16,
    admin_port: u16,
) -> ServiceResult<OctaneLaunch> {
    let state_dir = paths::native_octane_dir(&project.id)?;
    Ok(OctaneLaunch {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        project_path: PathBuf::from(&project.path),
        php_binary: paths::php_binary_path(version, "cli")?,
        php_config_dir: paths::php_config_dir(version)?,
        frankenphp_dir: paths::frankenphp_dir(version)?,
        caddyfile: state_dir.join(CADDYFILE),
        state_dir,
        port,
        admin_port,
        bin_dir: paths::bin_dir()?,
    })
}

/// Starts a project's server: the FrankenPHP of its version installed on
/// demand, the Caddyfile rendered from the stub of its Octane, then the
/// server, once it listens on both its ports. The Proxy local and a running
/// tunnel follow a pair this start drew, once the server listens on it.
/// When another program took a port of the pair since its allocation, the
/// project trades the pair for a free one: a route left on that port would
/// reach the other program. A server that does not start gives its pair
/// back, and the project is served by its PHP-FPM until a start draws a
/// pair again (ADR 0028).
pub(super) async fn start_native_octane(state: &AppState, project: &Project) -> ServiceResult<()> {
    match start_on_a_pair(state, project).await {
        Ok(drawn) => {
            if drawn {
                follow_project_ports(state, &project.id).await;
            }
            Ok(())
        }
        Err(failure) => {
            fall_back_to_fpm(state, project).await;
            Err(failure)
        }
    }
}

/// Starts a project's server on the pair its row holds, on a pair drawn
/// when it holds none, or on a new one when another program took a port of
/// it. Returns whether the server listens on a pair this start drew.
async fn start_on_a_pair(state: &AppState, project: &Project) -> ServiceResult<bool> {
    let version = project_php_version(state, project).await?;
    crate::domain::services::php::frankenphp::ensure(&state.emitter, &version).await?;
    let drawn = project.octane_port.is_none() || project.octane_admin_port.is_none();
    let launch = native_octane_launch(state, project, &version).await?;
    let pair = (launch.port, launch.admin_port);
    match start_on_its_ports(state, project, launch).await {
        Ok(()) => Ok(drawn),
        Err(
            ServiceError::PortInUse { port, process_info }
            | ServiceError::PortPublished {
                port, process_info, ..
            }
            | ServiceError::PortManaged {
                port, process_info, ..
            },
        ) => {
            log::warn!(
                "[Octane] Port {port} of {} is held by {process_info}: the server takes another pair",
                project.name
            );
            release_pair(state, project, pair).await?;
            let launch = native_octane_launch(state, project, &version).await?;
            start_on_its_ports(state, project, launch).await?;
            Ok(true)
        }
        Err(failure) => Err(failure),
    }
}

/// Gives back the pair of a project whose server did not start, then
/// renders the project to the PHP-FPM of its version, started first, on the
/// Proxy local and a running tunnel: no route is left on a port no server
/// of the project listens on. Each failure is logged, the failure of the
/// start being the one the caller reports.
pub(crate) async fn fall_back_to_fpm(state: &AppState, project: &Project) {
    match state.projects.service.get_project(&project.id).await {
        Ok(current) => {
            if let (Some(port), Some(admin_port)) = (current.octane_port, current.octane_admin_port)
                && let Err(e) = release_pair(state, project, (port, admin_port)).await
            {
                log::warn!(
                    "[Octane] The pair of {} that no server listens on stays in its row: {e}",
                    project.name
                );
            }
        }
        Err(e) => log::warn!(
            "[Octane] The row of {} was not read again: {e}",
            project.name
        ),
    }
    if let Err(e) = ensure_fpm(state, project).await {
        log::warn!(
            "[Octane] The PHP-FPM of {} did not start: {e}",
            project.name
        );
    }
    follow_project_ports(state, &project.id).await;
}

/// Clears a project's pair from its row, when the row still holds it.
async fn release_pair(state: &AppState, project: &Project, pair: (u16, u16)) -> ServiceResult<()> {
    SqliteProjectRepository::new(state.db.clone())
        .release_octane_ports(&project.id, pair.0, pair.1)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))
}

/// Starts the PHP-FPM of the version a native project runs on, its own or
/// the default one, when it does not run yet: what serves the project once
/// it leaves its Octane server.
pub(crate) async fn ensure_fpm(state: &AppState, project: &Project) -> ServiceResult<()> {
    let version = project_php_version(state, project).await?;
    crate::domain::services::php::start_fpm_internal(&version, state.php.running_fpm.clone()).await
}

/// Writes the Caddyfile of a launch and starts its server.
async fn start_on_its_ports(
    state: &AppState,
    project: &Project,
    launch: OctaneLaunch,
) -> ServiceResult<()> {
    native_octane::write_caddyfile(
        Path::new(&project.path),
        &crate::domain::services::php::frankenphp::extension_dir(&launch.frankenphp_dir),
        &launch.caddyfile,
    )?;
    state.projects.native_octane.start(launch).await
}

/// Renders a project again from the pair its row holds now, on the Proxy
/// local and on a running tunnel.
pub(crate) async fn follow_project_ports(state: &AppState, project_id: &str) {
    render_project_again(&state.db, &state.caddy.running, &state.tunnels, project_id).await;
}

/// A failure is logged: the next rendering of the project reads the same row.
pub(crate) async fn render_project_again(
    pool: &sqlx::SqlitePool,
    caddy_running: &Arc<RwLock<Option<caddy::RunningCaddy>>>,
    tunnels: &RwLock<HashMap<String, RunningTunnel>>,
    project_id: &str,
) {
    if let Err(e) =
        caddy::reconcile_and_reload_project(pool, project_id, caddy_running.clone()).await
    {
        log::warn!("[Projects] The Proxy local did not follow the ports of {project_id}: {e}");
    }
    let tunneled = match SqliteProjectRepository::new(pool.clone())
        .get_by_id(project_id)
        .await
    {
        Ok(project) => {
            crate::commands::services::cloudflared::refresh_project_tunnel(pool, tunnels, &project)
                .await
        }
        Err(e) => Err(e.into()),
    };
    if let Err(e) = tunneled {
        log::warn!("[Projects] A running tunnel did not follow the ports of {project_id}: {e}");
    }
}

/// Reloads the workers of a project's native server gracefully, with the
/// server's own environment: what the watcher drives on saves (ADR 0018).
pub(crate) async fn reload_native_octane(
    pool: &sqlx::SqlitePool,
    project_id: &str,
) -> ServiceResult<()> {
    let project = SqliteProjectRepository::new(pool.clone())
        .get_by_id(project_id)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let version = resolved_version(pool, &project.php_version).await?;
    let launch = launch_for_ports(
        &project,
        &version,
        project.octane_port.unwrap_or_default(),
        project.octane_admin_port.unwrap_or_default(),
    )?;
    let output = launch
        .reload_command(std::env::var_os("PATH").as_deref())?
        .output()
        .await
        .map_err(crate::infra::error::InfraError::Io)?;
    if output.status.success() {
        return Ok(());
    }
    // Artisan prints its own errors on stdout, PHP its fatal ones on stderr.
    let printed = [&output.stderr, &output.stdout]
        .into_iter()
        .map(|stream| String::from_utf8_lossy(stream).trim().to_string())
        .find(|text| !text.is_empty())
        .unwrap_or_else(|| output.status.to_string());
    Err(ServiceError::InitFailed(format!(
        "octane:reload of {} failed: {printed}",
        project.name
    )))
}
