//! Tauri commands for Caddy management.

use super::manager::{
    reconcile_all_projects_internal, reconcile_project_internal, reload_caddy_internal,
    reload_if_running, start_caddy_internal, stop_caddy_internal,
};
use super::model::CaddyStatus;
use crate::domain::services::php;
use crate::error::{AppError, Result};
use crate::infrastructure::db;
use crate::AppState;
use log::info;
use tauri::{AppHandle, State};

/// Starts the Caddy web server.
#[tauri::command]
pub async fn start_caddy(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    // Reconcile all projects first
    reconcile_all_projects_internal(&state.db).await?;

    // Start PHP-FPM for all PHP versions used by projects
    let versions = db::get_distinct_php_versions(&state.db).await?;
    info!(
        "[Caddy] Starting PHP-FPM for {} version(s): {:?}",
        versions.len(),
        versions
    );
    for version in &versions {
        php::start_fpm_internal(version, state.running_fpm.clone()).await?;
    }

    start_caddy_internal(&app, state.running_caddy.clone()).await
}

/// Stops the Caddy web server and all PHP-FPM processes.
#[tauri::command]
pub async fn stop_caddy(state: State<'_, AppState>) -> Result<()> {
    info!("[Caddy] Stop requested...");

    {
        let caddy = state.running_caddy.read().await;
        if caddy.is_none() {
            info!("[Caddy] Not running, returning error");
            return Err(AppError::CaddyNotRunning);
        }
    }

    // Stop Caddy first
    info!("[Caddy] Stopping Caddy...");
    stop_caddy_internal(state.running_caddy.clone()).await;

    // Stop all PHP-FPM processes that were started with Caddy
    info!("[Caddy] Stopping all PHP-FPM processes...");
    php::stop_all_fpm_internal(state.running_fpm.clone()).await;

    info!("[Caddy] All services stopped");
    Ok(())
}

/// Reloads the Caddy configuration.
#[tauri::command]
pub async fn reload_caddy(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    {
        let caddy = state.running_caddy.read().await;
        if caddy.is_none() {
            return Err(AppError::CaddyNotRunning);
        }
    }

    reload_caddy_internal(&app).await
}

/// Gets the current Caddy status.
#[tauri::command]
pub async fn get_caddy_status(state: State<'_, AppState>) -> Result<CaddyStatus> {
    let caddy = state.running_caddy.read().await;

    if caddy.is_some() {
        Ok(CaddyStatus::Running)
    } else {
        Ok(CaddyStatus::Stopped)
    }
}

/// Reconciles a single project's Caddyfile and reloads Caddy if needed.
#[tauri::command]
pub async fn reconcile_project(
    app: AppHandle,
    project_id: String,
    state: State<'_, AppState>,
) -> Result<()> {
    if reconcile_project_internal(&state.db, &project_id).await? {
        reload_if_running(&app, &state.running_caddy).await?;
    }
    Ok(())
}

/// Reconciles all projects' Caddyfiles and reloads Caddy if needed.
#[tauri::command]
pub async fn reconcile_all_projects(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    if reconcile_all_projects_internal(&state.db).await? {
        reload_if_running(&app, &state.running_caddy).await?;
    }
    Ok(())
}
