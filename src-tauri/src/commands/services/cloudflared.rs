//! Tauri commands for cloudflared tunnel management.

use crate::AppState;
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

/// Starts a Quick Tunnel for a project.
/// Returns the public tunnel URL.
#[tauri::command]
#[specta::specta]
pub async fn start_quick_tunnel(project_id: String, state: State<'_, AppState>) -> Result<String> {
    let project = SqliteProjectRepository::new(state.db.clone())
        .get_by_id(&project_id)
        .await?;

    let emitter = &state.emitter;
    let url = manager::start_tunnel_internal(
        emitter,
        &project_id,
        &project.local_url,
        state.tunnels.clone(),
    )
    .await?;

    // Write tunnel config so the reverse proxy serves the public hostname
    let current_mode = mode::get_current_mode(&state.db).await;
    if let Some(hostname) = manager::extract_hostname(&url) {
        match current_mode {
            DevMode::Native => {
                let default_php = php_repo::get_default_php_version(&state.db).await?;
                let _ = caddy::write_tunnel_caddyfile(
                    &project,
                    &hostname,
                    project.sharing_password_hash.as_deref(),
                    &default_php,
                );
                let _ = caddy::reload_caddy_internal().await;
            }
            DevMode::Docker => {
                let _ = traefik::write_tunnel_traefik_config(
                    &project,
                    &hostname,
                    project.sharing_password_hash.as_deref(),
                );
                // No reload needed — Traefik watches the dynamic directory
            }
        }
    }

    Ok(url)
}

/// Stops a Quick Tunnel for a project.
#[tauri::command]
#[specta::specta]
pub async fn stop_quick_tunnel(project_id: String, state: State<'_, AppState>) -> Result<()> {
    manager::stop_tunnel_internal(&state.emitter, &project_id, state.tunnels.clone()).await;

    // Remove tunnel config for the current mode
    let project = SqliteProjectRepository::new(state.db.clone())
        .get_by_id(&project_id)
        .await?;
    let current_mode = mode::get_current_mode(&state.db).await;
    match current_mode {
        DevMode::Native => {
            let _ = caddy::remove_tunnel_caddyfile(&project.name);
            let _ = caddy::reload_caddy_internal().await;
        }
        DevMode::Docker => {
            let _ = traefik::remove_tunnel_traefik_config(&project.name);
        }
    }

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

    let password_hash = if enabled {
        let password = manager::generate_sharing_password()?;
        let hash = manager::hash_password_with_caddy(&password)?;
        repo.update_sharing_password(&project_id, Some(&password), Some(&hash))
            .await?;
        info!(
            "[Cloudflared] Sharing password set for project {}",
            project_id
        );
        Some(hash)
    } else {
        repo.update_sharing_password(&project_id, None, None)
            .await?;
        info!(
            "[Cloudflared] Sharing password cleared for project {}",
            project_id
        );
        None
    };

    // If tunnel is active, update its config with the new password state
    let tunnels = state.tunnels.read().await;
    if let Some(tunnel) = tunnels.get(&project_id) {
        let project = repo.get_by_id(&project_id).await?;
        if let Some(hostname) = manager::extract_hostname(&tunnel.public_url) {
            let current_mode = mode::get_current_mode(&state.db).await;
            match current_mode {
                DevMode::Native => {
                    let _ = caddy::write_tunnel_caddyfile(
                        &project,
                        &hostname,
                        password_hash.as_deref(),
                        &default_php,
                    );
                    let _ = caddy::reload_caddy_internal().await;
                }
                DevMode::Docker => {
                    let _ = traefik::write_tunnel_traefik_config(
                        &project,
                        &hostname,
                        password_hash.as_deref(),
                    );
                }
            }
        }
    }
    drop(tunnels);

    let updated_project = repo.get_by_id(&project_id).await?;
    state.emitter.emit_serialized(
        events::PROJECT_UPDATED,
        &typed_events::ProjectUpdated {
            project: updated_project,
        },
    );

    Ok(())
}
