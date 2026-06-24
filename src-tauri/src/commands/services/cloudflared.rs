//! Tauri commands for cloudflared tunnel management.

use crate::AppState;
use crate::domain::projects::Project;
use crate::domain::projects::repository::{ProjectRepository, SqliteProjectRepository};
use crate::domain::services::cloudflared::manager;
use crate::domain::services::cloudflared::model::{TunnelState, TunnelStatusResponse};
use crate::domain::services::php::repository as php_repo;
use crate::domain::services::{caddy, mode, traefik};
use crate::domain::settings::DevMode;
use crate::error::Result;
use crate::shared::constants::events;
use crate::shared::events as typed_events;
use log::info;
use std::collections::HashMap;
use tauri::State;

async fn apply_tunnel_config(
    mode: DevMode,
    project: &Project,
    hostname: &str,
    password_hash: Option<&str>,
    default_php: &str,
) -> Result<()> {
    match mode {
        DevMode::Native => {
            caddy::write_tunnel_caddyfile(project, hostname, password_hash, default_php)?;
            caddy::reload_caddy_internal().await?;
        }
        DevMode::Docker => {
            traefik::write_tunnel_traefik_config(project, hostname, password_hash).await?;
        }
    }
    Ok(())
}

async fn remove_tunnel_config(mode: DevMode, project_name: &str) {
    match mode {
        DevMode::Native => {
            let _ = caddy::remove_tunnel_caddyfile(project_name);
            let _ = caddy::reload_caddy_internal().await;
        }
        DevMode::Docker => {
            let _ = traefik::remove_tunnel_traefik_config(project_name);
        }
    }
}

/// Tears down a project's tunnel: stops the running cloudflared process and
/// removes its proxy config, so deleting the project leaves neither a zombie
/// tunnel nor an orphaned Caddy/Traefik tunnel file.
///
/// No-op unless a tunnel is actually running for the project — a tunnel config
/// file only exists while a tunnel is up, so skipping spares a needless Caddy
/// reload (which matters when deleting a whole directory of projects at once).
pub(crate) async fn teardown_project_tunnel(state: &AppState, project: &Project) {
    if !state.tunnels.read().await.contains_key(&project.id) {
        return;
    }
    manager::stop_tunnel_internal(&state.emitter, &project.id, state.tunnels.clone()).await;
    let current_mode = mode::get_current_mode(&state.db).await;
    remove_tunnel_config(current_mode, &project.name).await;
}

/// Starts a Quick Tunnel for a project.
/// Returns the public tunnel URL.
#[tauri::command]
#[specta::specta]
pub async fn start_quick_tunnel(project_id: String, state: State<'_, AppState>) -> Result<String> {
    let project = SqliteProjectRepository::new(state.db.clone())
        .get_by_id(&project_id)
        .await?;

    let emitter = &state.emitter;
    let (url, tunnel_pid, exit_rx) = manager::start_tunnel_internal(
        emitter,
        &project_id,
        &project.local_url,
        state.tunnels.clone(),
    )
    .await?;

    let current_mode = mode::get_current_mode(&state.db).await;
    if let Some(hostname) = manager::extract_hostname(&url) {
        let default_php = php_repo::get_default_php_version(&state.db).await?;
        if let Err(e) = apply_tunnel_config(
            current_mode,
            &project,
            &hostname,
            project.sharing_password_hash.as_deref(),
            &default_php,
        )
        .await
        {
            // The public URL would route to nothing — tear the tunnel back down
            // instead of returning a URL that does not work.
            manager::stop_tunnel_internal(emitter, &project_id, state.tunnels.clone()).await;
            remove_tunnel_config(current_mode, &project.name).await;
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
            if manager::reconcile_exited_tunnel(&emitter, &supervised_id, tunnel_pid, tunnels).await
                && let Ok(project) = SqliteProjectRepository::new(db.clone())
                    .get_by_id(&supervised_id)
                    .await
            {
                let mode = mode::get_current_mode(&db).await;
                remove_tunnel_config(mode, &project.name).await;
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
    let current_mode = mode::get_current_mode(&state.db).await;
    remove_tunnel_config(current_mode, &project.name).await;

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
    let default_php = php_repo::get_default_php_version(&state.db).await?;

    // Compute the new password state without persisting it yet.
    let (password, password_hash) = if enabled {
        let password = manager::generate_sharing_password()?;
        let hash = manager::hash_password_with_caddy(&password)?;
        (Some(password), Some(hash))
    } else {
        (None, None)
    };

    // If the tunnel is active, apply the new config FIRST so a failure aborts the
    // whole operation — the persisted state and the running tunnel can never
    // disagree, and the UI never reports a password it didn't actually enforce.
    // Snapshot the URL under a short read, then release the lock before any DB /
    // Caddy work (don't hold `state.tunnels` across the Caddy reload).
    let public_url = state
        .tunnels
        .read()
        .await
        .get(&project_id)
        .map(|t| t.public_url.clone());
    if let Some(public_url) = public_url {
        let project = repo.get_by_id(&project_id).await?;
        if let Some(hostname) = manager::extract_hostname(&public_url) {
            let current_mode = mode::get_current_mode(&state.db).await;
            apply_tunnel_config(
                current_mode,
                &project,
                &hostname,
                password_hash.as_deref(),
                &default_php,
            )
            .await?;
        }
    }

    // Persist only after the running tunnel (if any) accepted the new config. If
    // this DB write fails after a successful apply, the live tunnel briefly
    // enforces a password that wasn't persisted; it self-heals on the next tunnel
    // restart (which re-applies from the persisted state) — an acceptable trade
    // for never persisting a password the tunnel rejected.
    repo.update_sharing_password(&project_id, password.as_deref(), password_hash.as_deref())
        .await?;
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
