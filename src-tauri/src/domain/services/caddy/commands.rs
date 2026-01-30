//! Tauri commands for Caddy management.

use super::manager::{
    reconcile_all_projects_internal, reconcile_project_internal, reload_caddy_internal,
    reload_if_running, start_caddy_internal, stop_caddy_internal,
};
use super::model::{CaddyStatus, CaddyStatusResponse};
use crate::domain::services::php;
use crate::error::{AppError, Result};
use crate::infrastructure::db;
use crate::AppState;
use log::info;
use tauri::State;

/// Starts the Caddy web server.
#[tauri::command]
pub async fn start_caddy(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<()> {
    // Clear any previous startup error since user is manually starting
    *state.caddy_startup_error.write().await = None;

    // Start PHP-FPM for all PHP versions used by projects (with "default" resolved)
    let versions = db::get_php_versions_for_fpm(&state.db).await?;
    info!(
        "[Caddy] Starting PHP-FPM for {} version(s): {:?}",
        versions.len(),
        versions
    );
    for version in &versions {
        php::start_fpm_internal(version, state.running_fpm.clone()).await?;
    }

    start_caddy_internal(app, &state.db, state.running_caddy.clone(), state.caddy_logs.clone()).await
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
pub async fn reload_caddy(state: State<'_, AppState>) -> Result<()> {
    {
        let caddy = state.running_caddy.read().await;
        if caddy.is_none() {
            return Err(AppError::CaddyNotRunning);
        }
    }

    reload_caddy_internal().await
}

/// Gets the current Caddy status including any startup error.
#[tauri::command]
pub async fn get_caddy_status(state: State<'_, AppState>) -> Result<CaddyStatusResponse> {
    let caddy = state.running_caddy.read().await;
    let startup_error = state.caddy_startup_error.read().await;

    let status = if caddy.is_some() {
        CaddyStatus::Running
    } else {
        CaddyStatus::Stopped
    };

    Ok(CaddyStatusResponse {
        status,
        startup_error: startup_error.clone(),
    })
}

/// Reconciles a single project's Caddyfile and reloads Caddy if needed.
#[tauri::command]
pub async fn reconcile_project(project_id: String, state: State<'_, AppState>) -> Result<()> {
    if reconcile_project_internal(&state.db, &project_id).await? {
        reload_if_running(&state.running_caddy).await?;
    }
    Ok(())
}

/// Reconciles all projects' Caddyfiles and reloads Caddy if needed.
#[tauri::command]
pub async fn reconcile_all_projects(state: State<'_, AppState>) -> Result<()> {
    if reconcile_all_projects_internal(&state.db).await? {
        reload_if_running(&state.running_caddy).await?;
    }
    Ok(())
}

/// Gets the buffered Caddy logs.
#[tauri::command]
pub fn get_caddy_logs(state: State<'_, AppState>) -> Vec<String> {
    state
        .caddy_logs
        .read()
        .map(|logs| logs.iter().cloned().collect())
        .unwrap_or_default()
}

/// Gets the current PKI status (for setup dialog).
#[tauri::command]
pub fn get_pki_status() -> super::pki::PkiStatus {
    super::pki::check_pki_status()
}

/// Sets up PKI (generates CA and installs to trust stores).
#[tauri::command]
pub fn setup_pki() -> Result<()> {
    super::pki::ensure_pki_ready()
}
