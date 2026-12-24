//! Tauri commands for Caddy management.

use crate::AppState;
use crate::domain::services::caddy::CaddyServiceState;
use crate::domain::services::caddy::manager::{
    reconcile_all_projects_internal, reconcile_project_internal, reload_caddy_internal,
    reload_if_running, start_caddy_internal, stop_caddy_internal,
};
use crate::domain::services::caddy::model::{CaddyStatus, CaddyStatusResponse};
use crate::domain::services::caddy::pki::PkiStatus;
use crate::domain::services::error::ServiceError;
use crate::domain::services::php;
use crate::domain::services::php::RunningFpm;
use crate::domain::services::php::repository as php_repo;
use crate::domain::settings::repository as settings_repo;
use crate::error::Result;
use crate::shared::event_emitter::EventEmitter;
use log::info;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::State;
use tokio::sync::RwLock;

/// Starts PHP-FPM for all project versions, then starts Caddy.
///
/// Takes owned handles (not `&AppState`) so the exact same sequence can run both
/// from a command and from a detached `tokio::spawn` (background PKI startup).
async fn start_fpm_and_caddy(
    emitter: EventEmitter,
    db: SqlitePool,
    caddy: CaddyServiceState,
    php_running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
) -> Result<()> {
    let versions = php_repo::get_php_versions_for_fpm(&db).await?;
    for version in &versions {
        php::start_fpm_internal(version, php_running_fpm.clone()).await?;
    }
    Ok(start_caddy_internal(emitter, &db, &caddy).await?)
}

/// Starts the Caddy web server.
#[tauri::command]
pub async fn start_caddy(state: State<'_, AppState>) -> Result<()> {
    // Clear any previous startup error since user is manually starting
    *state.caddy.startup_error.write().await = None;
    start_fpm_and_caddy(
        state.emitter.clone(),
        state.db.clone(),
        state.caddy.clone(),
        state.php.running_fpm.clone(),
    )
    .await
}

/// Stops the Caddy web server and all PHP-FPM processes.
#[tauri::command]
pub async fn stop_caddy(state: State<'_, AppState>) -> Result<()> {
    info!("[Caddy] Stop requested...");

    if state.caddy.running.read().await.is_none() {
        info!("[Caddy] Not running, returning error");
        return Err(ServiceError::NotRunning("Caddy".into()).into());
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
        return Err(ServiceError::NotRunning("Caddy".into()).into());
    }

    Ok(reload_caddy_internal().await?)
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
    crate::domain::services::singleton::get_logs(&state.caddy.logs)
}

/// Gets the current PKI status for the setup dialog, once the launch has
/// settled the bundled binaries: under Linux the status reads the bind
/// capability of Caddy, which a Caddy replaced by this launch does not carry
/// yet, and a status read before the replacement would call it ready.
#[tauri::command]
pub async fn get_pki_status(app: tauri::AppHandle) -> PkiStatus {
    use tauri::Manager;
    pki_status_once_settled(
        &app.state::<AppState>().bundled_settled,
        crate::domain::services::caddy::pki::check_pki_status,
    )
    .await
}

/// Runs `check` off the async workers once `settled` reads true.
async fn pki_status_once_settled(
    settled: &tokio::sync::watch::Sender<bool>,
    check: impl FnOnce() -> PkiStatus + Send + 'static,
) -> PkiStatus {
    // The sender lives in the managed state as long as the app does.
    let _ = settled.subscribe().wait_for(|settled| *settled).await;
    tokio::task::spawn_blocking(check)
        .await
        .unwrap_or_else(|_| PkiStatus::needs_installation())
}

/// Sets up PKI (generates CA and installs to trust stores), and returns the
/// databases of the browsers that refused it.
/// Caddy/FPM startup is fire-and-forget so the UI is never blocked.
#[tauri::command]
pub async fn setup_pki(state: State<'_, AppState>) -> Result<Vec<String>> {
    let caddy_binary = crate::infra::paths::caddy_binary_path()?;
    let refused_databases = tokio::task::spawn_blocking(move || {
        crate::domain::services::caddy::pki::ensure_pki_ready(&caddy_binary)
    })
    .await
    .map_err(|e| ServiceError::Pki(format!("PKI task panicked: {e}")))??;

    // Keep the historical completion marker. Trust itself is always checked live.
    settings_repo::set_pki_completed(&state.db).await?;

    // Fire-and-forget: start Caddy+FPM in the background using the same sequence
    // as the manual start path.
    let emitter = state.emitter.clone();
    let db = state.db.clone();
    let caddy = state.caddy.clone();
    let php_running_fpm = state.php.running_fpm.clone();
    tokio::spawn(async move {
        if caddy.running.read().await.is_some() {
            return;
        }
        info!("[PKI] PKI ready, starting Caddy in background...");
        *caddy.startup_error.write().await = None;

        if let Err(e) = start_fpm_and_caddy(emitter, db, caddy.clone(), php_running_fpm).await {
            log::warn!("[PKI] Background Caddy start failed: {e}");
            // Store the serialized AppError so the frontend gets the typed,
            // i18n-formatted error its `AppError | null` contract expects.
            *caddy.startup_error.write().await = serde_json::to_value(&e).ok();
        }
    });

    Ok(refused_databases)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_pki_status_waits_for_the_bundled_binaries() {
        let settled = tokio::sync::watch::Sender::new(false);
        let early = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            pki_status_once_settled(&settled, || PkiStatus::Ready {
                refused_databases: Vec::new(),
            }),
        )
        .await;
        assert!(
            early.is_err(),
            "the status was read before the binaries settled"
        );

        settled.send_replace(true);
        assert!(matches!(
            pki_status_once_settled(&settled, PkiStatus::needs_installation).await,
            PkiStatus::NeedsInstallation { .. }
        ));
    }
}
