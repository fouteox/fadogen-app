//! Service auto-start orchestration.
//!
//! Starts Caddy and PHP-FPM services in parallel when the app launches.

use crate::domain::services::{caddy, php};
use crate::infrastructure::db;
use crate::AppState;
use log::{error, info};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::RwLock;

/// Starts Caddy and PHP-FPM on application launch.
///
/// Both services start in parallel since they are independent.
/// Errors are logged but don't crash the application.
pub async fn auto_start_services(app_handle: &tauri::AppHandle) {
    let state = app_handle.state::<AppState>();

    info!("[Startup] Auto-starting services...");

    // Start Caddy and PHP-FPM in parallel (independent)
    let caddy_handle = {
        let app = app_handle.clone();
        let pool = state.db.clone();
        let running_caddy = state.running_caddy.clone();
        let caddy_startup_error = state.caddy_startup_error.clone();
        let caddy_logs = state.caddy_logs.clone();
        tokio::spawn(async move { start_caddy(app, &pool, running_caddy, caddy_startup_error, caddy_logs).await })
    };

    let php_handle = {
        let pool = state.db.clone();
        let running_fpm = state.running_fpm.clone();
        tokio::spawn(async move { start_php_fpm(&pool, running_fpm).await })
    };

    // Wait for both to complete
    if let Err(e) = caddy_handle.await {
        error!("[Startup] Caddy task panicked: {}", e);
    }
    if let Err(e) = php_handle.await {
        error!("[Startup] PHP-FPM task panicked: {}", e);
    }

    info!("[Startup] Auto-start complete");
}

/// Reconciles Caddyfiles and starts Caddy.
/// Stores any error in `caddy_startup_error` for frontend display (serialized for i18n).
async fn start_caddy(
    app: tauri::AppHandle,
    pool: &sqlx::SqlitePool,
    running_caddy: Arc<RwLock<Option<caddy::RunningCaddy>>>,
    caddy_startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    caddy_logs: Arc<std::sync::RwLock<VecDeque<String>>>,
) {
    // Clear any previous error
    *caddy_startup_error.write().await = None;

    // Reconcile Caddyfiles before starting
    if let Err(e) = caddy::reconcile_all_projects_internal(pool).await {
        error!("[Startup] Caddy reconcile failed: {}", e);
        // Serialize AppError for i18n translation in frontend
        *caddy_startup_error.write().await = serde_json::to_value(&e).ok();
        return;
    }

    if let Err(e) = caddy::start_caddy_internal(app, running_caddy, caddy_logs).await {
        error!("[Startup] Caddy start failed: {}", e);
        // Serialize AppError for i18n translation in frontend
        *caddy_startup_error.write().await = serde_json::to_value(&e).ok();
    }
}

/// Starts PHP-FPM for all versions used by projects.
async fn start_php_fpm(
    pool: &sqlx::SqlitePool,
    running_fpm: Arc<RwLock<HashMap<String, php::RunningFpm>>>,
) {
    let versions = match db::get_distinct_php_versions(pool).await {
        Ok(v) => v,
        Err(e) => {
            error!("[Startup] Failed to get PHP versions: {}", e);
            return;
        }
    };

    if versions.is_empty() {
        info!("[Startup] No PHP versions to start (no projects)");
        return;
    }

    info!(
        "[Startup] Starting PHP-FPM for {} version(s): {:?}",
        versions.len(),
        versions
    );

    // Start all versions in parallel
    let handles: Vec<_> = versions
        .iter()
        .map(|version| {
            let v = version.clone();
            let fpm = running_fpm.clone();
            tokio::spawn(async move {
                if let Err(e) = php::start_fpm_internal(&v, fpm).await {
                    error!("[Startup] PHP-FPM {} failed: {}", v, e);
                }
            })
        })
        .collect();

    // Wait for all to complete
    for handle in handles {
        let _ = handle.await;
    }
}
