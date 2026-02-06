//! Tauri commands for cloudflared tunnel management.

use super::manager;
use super::model::{TunnelState, TunnelStatusResponse};
use crate::domain::services::caddy;
use crate::domain::services::mode;
use crate::domain::services::traefik;
use crate::domain::settings::DevMode;
use crate::error::Result;
use crate::domain::projects::repository as project_repo;
use crate::domain::services::php::repository as php_repo;
use crate::AppState;
use log::info;
use std::collections::HashMap;
use tauri::{Emitter, State};

/// Starts a Quick Tunnel for a project.
/// Returns the public tunnel URL.
#[tauri::command]
pub async fn start_quick_tunnel(
    project_id: String,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<String> {
    let project = project_repo::get_project_by_id(&state.db, &project_id).await?;

    let url = manager::start_tunnel_internal(
        &app,
        &project_id,
        &project.local_url,
        state.running_tunnels.clone(),
    )
    .await?;

    // Write tunnel config so the reverse proxy serves the public hostname
    let current_mode = mode::get_current_mode(&state.db).await;
    if let Some(hostname) = extract_hostname(&url) {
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
pub async fn stop_quick_tunnel(
    project_id: String,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<()> {
    manager::stop_tunnel_internal(&app, &project_id, state.running_tunnels.clone()).await;

    // Remove tunnel config for the current mode
    let project = project_repo::get_project_by_id(&state.db, &project_id).await?;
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
pub async fn get_tunnel_status(
    project_id: String,
    state: State<'_, AppState>,
) -> Result<TunnelStatusResponse> {
    let tunnels = state.running_tunnels.read().await;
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
pub async fn get_all_tunnel_statuses(
    state: State<'_, AppState>,
) -> Result<HashMap<String, TunnelState>> {
    let tunnels = state.running_tunnels.read().await;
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
pub async fn set_sharing_password(
    project_id: String,
    enabled: bool,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<()> {
    let default_php = php_repo::get_default_php_version(&state.db).await?;

    if enabled {
        let password = manager::generate_sharing_password();
        let hash = manager::hash_password_with_caddy(&password)?;

        project_repo::update_sharing_password(&state.db, &project_id, Some(&password), Some(&hash)).await?;
        info!(
            "[Cloudflared] Sharing password set for project {}",
            project_id
        );

        // If tunnel is active, update config with password
        let tunnels = state.running_tunnels.read().await;
        if let Some(tunnel) = tunnels.get(&project_id) {
            let current_mode = mode::get_current_mode(&state.db).await;
            let project = project_repo::get_project_by_id(&state.db, &project_id).await?;
            if let Some(hostname) = extract_hostname(&tunnel.public_url) {
                match current_mode {
                    DevMode::Native => {
                        let _ = caddy::write_tunnel_caddyfile(
                            &project,
                            &hostname,
                            Some(&hash),
                            &default_php,
                        );
                        let _ = caddy::reload_caddy_internal().await;
                    }
                    DevMode::Docker => {
                        let _ = traefik::write_tunnel_traefik_config(
                            &project,
                            &hostname,
                            Some(&hash),
                        );
                    }
                }
            }
        }
    } else {
        project_repo::update_sharing_password(&state.db, &project_id, None, None).await?;
        info!(
            "[Cloudflared] Sharing password cleared for project {}",
            project_id
        );

        // If tunnel is active, rewrite config without password
        let tunnels = state.running_tunnels.read().await;
        if let Some(tunnel) = tunnels.get(&project_id) {
            let current_mode = mode::get_current_mode(&state.db).await;
            let project = project_repo::get_project_by_id(&state.db, &project_id).await?;
            if let Some(hostname) = extract_hostname(&tunnel.public_url) {
                match current_mode {
                    DevMode::Native => {
                        let _ = caddy::write_tunnel_caddyfile(
                            &project,
                            &hostname,
                            None,
                            &default_php,
                        );
                        let _ = caddy::reload_caddy_internal().await;
                    }
                    DevMode::Docker => {
                        let _ = traefik::write_tunnel_traefik_config(
                            &project,
                            &hostname,
                            None,
                        );
                    }
                }
            }
        }
    }

    let updated_project = project_repo::get_project_by_id(&state.db, &project_id).await?;
    let _ = app.emit("project-updated", &updated_project);

    Ok(())
}

/// Extracts hostname from a URL.
fn extract_hostname(url: &str) -> Option<String> {
    manager::extract_hostname(url)
}
