//! Tauri commands for cloudflared tunnel management.

use crate::AppState;
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::projects::{Project, error::ProjectError, processes::sharing};
use crate::domain::services::cloudflared::manager;
use crate::domain::services::cloudflared::model::{
    RunningTunnel, TunnelState, TunnelStatusResponse,
};
use crate::domain::services::php::repository as php_repo;
use crate::error::Result;
use crate::shared::constants::events;
use crate::shared::events as typed_events;
use log::info;
use std::collections::HashMap;
use std::path::Path;
use tauri::State;
use tokio::sync::RwLock;

/// Tears down a project's tunnel: stops the running cloudflared process and
/// removes its proxy config, so deleting the project leaves neither a zombie
/// tunnel nor an orphaned tunnel Caddyfile.
///
/// No-op unless a tunnel is actually running for the project, a tunnel config
/// file only exists while a tunnel is up, so skipping spares a needless Caddy
/// reload (which matters when deleting a whole directory of projects at once).
pub(crate) async fn teardown_project_tunnel(state: &AppState, project: &Project) {
    if !state.tunnels.read().await.contains_key(&project.id) {
        return;
    }
    manager::stop_tunnel_internal(&state.emitter, &project.id, state.tunnels.clone()).await;
    manager::remove_tunnel_config(project).await;
}

/// Renders a project's running tunnel again from its row: a native project
/// with Octane on is served through its own server, and through its PHP-FPM
/// with Octane off (ADR 0028), so a change of the flag must reach the public
/// URL as it reaches the project's own domain. No-op without a running
/// tunnel.
pub(crate) async fn refresh_project_tunnel(
    pool: &sqlx::SqlitePool,
    tunnels: &RwLock<HashMap<String, RunningTunnel>>,
    project: &Project,
) -> Result<()> {
    let public_url = tunnels
        .read()
        .await
        .get(&project.id)
        .map(|tunnel| tunnel.public_url.clone());
    let Some(hostname) = public_url.as_deref().and_then(manager::extract_hostname) else {
        return Ok(());
    };
    let default_php = php_repo::get_default_php_version(pool).await?;
    manager::apply_tunnel_config(
        project,
        &hostname,
        project.sharing_password_hash.as_deref(),
        &default_php,
    )
    .await?;
    Ok(())
}

/// Renders a tunnel's route from the project's current row, refused for a
/// project that moved into the Container mode since its tunnel started.
async fn apply_current_tunnel_config(
    state: &AppState,
    project_id: &str,
    hostname: &str,
) -> Result<()> {
    let project = SqliteProjectRepository::new(state.db.clone())
        .get_by_id(project_id)
        .await?;
    manager::require_tunnels_available(&project)?;
    let default_php = php_repo::get_default_php_version(&state.db).await?;
    manager::apply_tunnel_config(
        &project,
        hostname,
        project.sharing_password_hash.as_deref(),
        &default_php,
    )
    .await?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn local_vite_assets(project_id: String, state: State<'_, AppState>) -> Result<bool> {
    let project = state.projects.service.get_project(&project_id).await?;
    Ok(sharing::hot(Path::new(&project.path))
        .await
        .map_err(ProjectError::from)?
        .is_some())
}

async fn build_assets(state: &AppState, project: &Project) -> Result<Option<sharing::Pause>> {
    let supervisor = &state.projects.processes;
    let _guard = supervisor.gestures.lock().await;
    let root = Path::new(&project.path);
    let marker = sharing::hot(root).await.map_err(ProjectError::from)?;
    let mut cmd = crate::commands::project_processes::npm();
    let path = supervisor
        .setup(crate::commands::project_processes::runtime_path(Vec::new()))
        .await?;
    cmd.env("PATH", path);
    cmd.current_dir(root)
        .env("APP_URL", &project.local_url)
        .args(["run", "build"]);
    supervisor
        .setup(supervisor.run_setup(cmd, "npm run build"))
        .await?;
    let Some(marker) = marker else {
        return Ok(None);
    };
    let pause = supervisor.pause_vite(&project.id, &marker);
    if let Some(current) = sharing::hot(root).await.map_err(ProjectError::from)? {
        if pause.is_none() || current != marker {
            return Err(ProjectError::InvalidInput(
                "Assets built. Stop the external Vite server before sharing.".into(),
            )
            .into());
        }
        // A forced group stop cannot run the plugin's exit hook. Only remove
        // the unchanged marker for the listener we verified and stopped.
        tokio::fs::remove_file(root.join("public/hot"))
            .await
            .map_err(ProjectError::from)?;
    }
    Ok(pause)
}

/// Starts a Quick Tunnel for a project. Refused for a container project,
/// whose Caddyfile is a `reverse_proxy` into its pod while a tunnel
/// Caddyfile is built for PHP-FPM only (ADR 0025). Returns the public tunnel
/// URL.
#[tauri::command]
#[specta::specta]
pub async fn start_quick_tunnel(
    project_id: String,
    build: bool,
    state: State<'_, AppState>,
) -> Result<String> {
    let project = SqliteProjectRepository::new(state.db.clone())
        .get_by_id(&project_id)
        .await?;
    manager::require_tunnels_available(&project)?;

    let pause = if build {
        build_assets(&state, &project).await?
    } else {
        None
    };
    let emitter = &state.emitter;
    let (url, tunnel_pid, exit_rx) = manager::start_tunnel_internal(
        emitter,
        &project_id,
        &project.local_url,
        state.tunnels.clone(),
    )
    .await?;

    if let Some(hostname) = manager::extract_hostname(&url) {
        // The route is rendered from the row read under the mode switch
        // lock: a gesture that moves the project, Octane on or off among
        // them, renders a running tunnel under the same lock, so it either
        // completed and the row says so, or runs after and finds this tunnel
        // to render again (ADR 0028).
        let applied = {
            let _mode_guard = state.mode_switch_lock.lock().await;
            apply_current_tunnel_config(&state, &project_id, &hostname).await
        };
        if let Err(e) = applied {
            // The public URL would route to nothing, tear the tunnel back down
            // instead of returning a URL that does not work.
            manager::stop_tunnel_internal(emitter, &project_id, state.tunnels.clone()).await;
            manager::remove_tunnel_config(&project).await;
            return Err(e);
        }
    }

    // Supervise the process: when cloudflared exits on its own, fully reconcile
    // (remove the entry, reap the child, drop the now-orphaned proxy config)
    // instead of leaving a zombie tunnel still reported as Running.
    {
        let tunnels = state.tunnels.clone();
        let emitter = state.emitter.clone();
        let db = state.db.clone();
        let supervised_id = project_id.clone();
        tokio::spawn(async move {
            let _ = exit_rx.await;
            drop(pause);
            if manager::reconcile_exited_tunnel(&emitter, &supervised_id, tunnel_pid, tunnels).await
                && let Ok(project) = SqliteProjectRepository::new(db.clone())
                    .get_by_id(&supervised_id)
                    .await
            {
                manager::remove_tunnel_config(&project).await;
            }
        });
    }

    Ok(url)
}

/// Stops a Quick Tunnel for a project.
#[tauri::command]
#[specta::specta]
pub async fn stop_quick_tunnel(project_id: String, state: State<'_, AppState>) -> Result<()> {
    manager::stop_tunnel_internal(&state.emitter, &project_id, state.tunnels.clone()).await;

    let project = SqliteProjectRepository::new(state.db.clone())
        .get_by_id(&project_id)
        .await?;
    manager::remove_tunnel_config(&project).await;

    Ok(())
}

/// Gets the tunnel status for a specific project.
#[tauri::command]
#[specta::specta]
pub async fn get_tunnel_status(
    project_id: String,
    state: State<'_, AppState>,
) -> Result<TunnelStatusResponse> {
    let tunnels = state.tunnels.read().await;
    let tunnel_state = match tunnels.get(&project_id) {
        Some(tunnel) => TunnelState::Running {
            url: tunnel.public_url.clone(),
        },
        None => TunnelState::Idle,
    };

    Ok(TunnelStatusResponse {
        state: tunnel_state,
    })
}

/// Gets the tunnel status for all projects.
#[tauri::command]
#[specta::specta]
pub async fn get_all_tunnel_statuses(
    state: State<'_, AppState>,
) -> Result<HashMap<String, TunnelState>> {
    let tunnels = state.tunnels.read().await;
    let mut statuses = HashMap::new();

    for (project_id, tunnel) in tunnels.iter() {
        statuses.insert(
            project_id.clone(),
            TunnelState::Running {
                url: tunnel.public_url.clone(),
            },
        );
    }

    Ok(statuses)
}

/// Enables or disables sharing password for a project.
#[tauri::command]
#[specta::specta]
pub async fn set_sharing_password(
    project_id: String,
    enabled: bool,
    state: State<'_, AppState>,
) -> Result<()> {
    let repo = SqliteProjectRepository::new(state.db.clone());
    // The same refusal as the tunnel start: a container project has no
    // PHP-FPM behind its hostname, and `apply_tunnel_config` below would
    // write a tunnel Caddyfile that proxies into nothing (ADR 0025).
    manager::require_tunnels_available(&repo.get_by_id(&project_id).await?)?;

    // Compute the new password state without persisting it yet.
    let (password, password_hash) = if enabled {
        let password = manager::generate_sharing_password()?;
        let hash = manager::hash_password_with_caddy(&password)?;
        (Some(password), Some(hash))
    } else {
        (None, None)
    };

    {
        // The route and the password are rendered and saved under the mode
        // switch lock, from the row read there: a gesture that moves the
        // project, Octane on or off among them, renders a running tunnel
        // under the same lock, from the row and its password, so neither
        // render lands over the other with a stale upstream (ADR 0028).
        let _mode_guard = state.mode_switch_lock.lock().await;
        let project = repo.get_by_id(&project_id).await?;
        manager::require_tunnels_available(&project)?;
        // If the tunnel is active, apply the new config FIRST so a failure
        // aborts the whole operation, the persisted state and the running
        // tunnel can never disagree, and the UI never reports a password it
        // didn't actually enforce. The URL is read under a short lock of
        // `state.tunnels`, never held across the Caddy reload.
        let public_url = state
            .tunnels
            .read()
            .await
            .get(&project_id)
            .map(|t| t.public_url.clone());
        if let Some(hostname) = public_url.as_deref().and_then(manager::extract_hostname) {
            let default_php = php_repo::get_default_php_version(&state.db).await?;
            manager::apply_tunnel_config(
                &project,
                &hostname,
                password_hash.as_deref(),
                &default_php,
            )
            .await?;
        }

        // Persist only after a running tunnel accepted the new config. If
        // this DB write fails after a successful apply, the live tunnel
        // briefly enforces a password that wasn't persisted. It self-heals
        // on the next tunnel restart, which re-applies from the persisted
        // state: an acceptable trade for never persisting a password the
        // tunnel rejected.
        repo.update_sharing_password(&project_id, password.as_deref(), password_hash.as_deref())
            .await?;
    }
    info!(
        "[Cloudflared] Sharing password {} for project {}",
        if enabled { "set" } else { "cleared" },
        project_id
    );

    let updated_project = repo.get_by_id(&project_id).await?;
    state.emitter.emit_serialized(
        events::PROJECT_UPDATED,
        &typed_events::ProjectUpdated {
            project: updated_project,
        },
    );

    Ok(())
}
