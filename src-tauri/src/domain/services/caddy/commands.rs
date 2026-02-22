//! Tauri commands for Caddy management.

use super::manager::{
    reconcile_all_projects_internal, reconcile_project_internal, reload_caddy_internal,
    reload_if_running, start_caddy_internal, stop_caddy_internal,
};
use super::model::{CaddyStatus, CaddyStatusResponse};
use crate::domain::services::php;
use crate::domain::services::php::repository as php_repo;
use crate::domain::settings::repository as settings_repo;
use crate::error::{AppError, Result};
use crate::shared::constants::settings as keys;
use crate::AppState;
use log::info;
use tauri::{Manager, State};

/// Starts PHP-FPM for all project versions, then starts Caddy.
async fn start_fpm_and_caddy(app: tauri::AppHandle, state: &AppState) -> Result<()> {
    let versions = php_repo::get_php_versions_for_fpm(&state.db).await?;
    for version in &versions {
        php::start_fpm_internal(version, state.php.running_fpm.clone()).await?;
    }
    start_caddy_internal(
        app,
        &state.db,
        state.caddy.running.clone(),
        state.caddy.logs.clone(),
    )
    .await
}

/// Starts the Caddy web server.
#[tauri::command]
pub async fn start_caddy(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<()> {
    // Clear any previous startup error since user is manually starting
    *state.caddy.startup_error.write().await = None;
    start_fpm_and_caddy(app, &state).await
}

/// Stops the Caddy web server and all PHP-FPM processes.
#[tauri::command]
pub async fn stop_caddy(state: State<'_, AppState>) -> Result<()> {
    info!("[Caddy] Stop requested...");

    if state.caddy.running.read().await.is_none() {
        info!("[Caddy] Not running, returning error");
        return Err(AppError::ServiceNotRunning("Caddy".into()));
    }

    // Stop Caddy first
    info!("[Caddy] Stopping Caddy...");
    stop_caddy_internal(state.caddy.running.clone()).await;

    // Stop all PHP-FPM processes that were started with Caddy
    info!("[Caddy] Stopping all PHP-FPM processes...");
    php::stop_all_fpm_internal(state.php.running_fpm.clone()).await;

    info!("[Caddy] All services stopped");
    Ok(())
}

/// Reloads the Caddy configuration.
#[tauri::command]
pub async fn reload_caddy(state: State<'_, AppState>) -> Result<()> {
    if state.caddy.running.read().await.is_none() {
        return Err(AppError::ServiceNotRunning("Caddy".into()));
    }

    reload_caddy_internal().await
}

/// Gets the current Caddy status including any startup error.
#[tauri::command]
pub async fn get_caddy_status(state: State<'_, AppState>) -> Result<CaddyStatusResponse> {
    let caddy = state.caddy.running.read().await;
    let startup_error = state.caddy.startup_error.read().await;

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
        reload_if_running(&state.caddy.running).await?;
    }
    Ok(())
}

/// Reconciles all projects' Caddyfiles and reloads Caddy if needed.
#[tauri::command]
pub async fn reconcile_all_projects(state: State<'_, AppState>) -> Result<()> {
    if reconcile_all_projects_internal(&state.db).await? {
        reload_if_running(&state.caddy.running).await?;
    }
    Ok(())
}

/// Gets the buffered Caddy logs.
#[tauri::command]
pub fn get_caddy_logs(state: State<'_, AppState>) -> Vec<String> {
    crate::domain::services::common::get_logs(&state.caddy.logs)
}

/// Gets the current PKI status (for setup dialog).
#[tauri::command]
pub fn get_pki_status() -> super::pki::PkiStatus {
    super::pki::check_pki_status()
}

/// Sets up PKI (generates CA and installs to trust stores).
/// Caddy/FPM startup is fire-and-forget so the UI is never blocked.
#[tauri::command]
pub async fn setup_pki(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<()> {
    let caddy_binary = crate::infrastructure::paths::caddy_binary_path()?;
    tokio::task::spawn_blocking(move || super::pki::ensure_pki_ready(&caddy_binary))
        .await
        .map_err(|e| AppError::Pki(format!("PKI task panicked: {e}")))??;

    // Persist the flag so we skip the PKI dialog on subsequent launches
    settings_repo::set_setting(&state.db, keys::PKI_COMPLETED, "true").await?;

    // Fire-and-forget: start Caddy+FPM in the background
    tokio::spawn(async move {
        let state: &AppState = app.state::<AppState>().inner();
        if state.caddy.running.read().await.is_some() {
            return;
        }
        info!("[PKI] PKI ready, starting Caddy in background...");
        *state.caddy.startup_error.write().await = None;
        if let Err(e) = start_fpm_and_caddy(app.clone(), state).await {
            log::warn!("[PKI] Background Caddy/FPM start failed: {e}");
            *state.caddy.startup_error.write().await =
                Some(serde_json::Value::String(e.to_string()));
        }
    });

    Ok(())
}
