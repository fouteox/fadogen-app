//! Service auto-start orchestration.
//!
//! Starts services based on the current development mode when the app launches.
//! - Native mode: Caddy, PHP-FPM, and datastore services
//! - Docker mode: Traefik container

use crate::domain::services::{caddy, datastore, mode, php, traefik};
use crate::domain::settings::repository::get_dev_mode;
use crate::domain::settings::DevMode;
use crate::infrastructure::db;
use crate::AppState;
use log::{error, info};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::RwLock;

/// Starts services based on the current mode on application launch.
///
/// Errors are logged but don't crash the application.
pub async fn auto_start_services(app_handle: &tauri::AppHandle) {
    let state = app_handle.state::<AppState>();
    let pool = &state.db;

    // Get current mode from settings
    let current_mode = get_dev_mode(pool).await.unwrap_or_default();
    info!("[Startup] Current mode: {:?}", current_mode);

    // Ensure PKI is ready (used by both Caddy and Traefik)
    if let Err(e) = caddy::pki::ensure_pki_ready() {
        error!("[Startup] PKI setup failed: {}", e);
        // Continue anyway - HTTPS will fail but HTTP might still work
    }

    match current_mode {
        DevMode::Native => {
            info!("[Startup] Starting native services...");
            start_native_services(app_handle).await;
        }
        DevMode::Docker => {
            info!("[Startup] Starting Docker mode services...");
            start_docker_services(app_handle).await;
        }
    }

    info!("[Startup] Auto-start complete");
}

/// Starts native mode services (Caddy, PHP-FPM, Datastore).
async fn start_native_services(app_handle: &tauri::AppHandle) {
    let state = app_handle.state::<AppState>();

    // Start Caddy and PHP-FPM in parallel (independent)
    let caddy_handle = {
        let app = app_handle.clone();
        let pool = state.db.clone();
        let running_caddy = state.running_caddy.clone();
        let caddy_startup_error = state.caddy_startup_error.clone();
        let caddy_logs = state.caddy_logs.clone();
        tokio::spawn(async move {
            start_caddy_services(app, &pool, running_caddy, caddy_startup_error, caddy_logs).await
        })
    };

    let php_handle = {
        let pool = state.db.clone();
        let running_fpm = state.running_fpm.clone();
        tokio::spawn(async move { start_php_fpm(&pool, running_fpm).await })
    };

    let datastore_handle = {
        let app = app_handle.clone();
        let pool = state.db.clone();
        let running_services = state.running_services.clone();
        let service_logs = state.service_logs.clone();
        let startup_errors = state.datastore_startup_errors.clone();
        tokio::spawn(async move {
            start_datastore_services(&app, &pool, running_services, service_logs, startup_errors)
                .await
        })
    };

    // Wait for all to complete
    if let Err(e) = caddy_handle.await {
        error!("[Startup] Caddy task panicked: {}", e);
    }
    if let Err(e) = php_handle.await {
        error!("[Startup] PHP-FPM task panicked: {}", e);
    }
    if let Err(e) = datastore_handle.await {
        error!("[Startup] Datastore services task panicked: {}", e);
    }
}

/// Starts Docker mode services (Traefik).
async fn start_docker_services(app_handle: &tauri::AppHandle) {
    // Check Docker availability
    if !mode::check_docker_running() {
        error!("[Startup] Docker not running, cannot start Traefik");
        return;
    }

    // Start Traefik
    if let Err(e) = traefik::start_traefik(app_handle).await {
        error!("[Startup] Traefik failed: {}", e);
    }
}

/// Starts Caddy and stores any error for frontend display (serialized for i18n).
/// Public for use by mode manager.
pub async fn start_caddy_services(
    app: tauri::AppHandle,
    pool: &sqlx::SqlitePool,
    running_caddy: Arc<RwLock<Option<caddy::RunningCaddy>>>,
    caddy_startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    caddy_logs: Arc<std::sync::RwLock<VecDeque<String>>>,
) {
    *caddy_startup_error.write().await = None;

    if let Err(e) = caddy::start_caddy_internal(app, pool, running_caddy, caddy_logs).await {
        error!("[Startup] Caddy start failed: {}", e);
        // Serialize AppError for i18n translation in frontend
        *caddy_startup_error.write().await = serde_json::to_value(&e).ok();
    }
}

/// Starts PHP-FPM for all versions used by projects plus the default version.
/// Public for use by mode manager.
pub async fn start_php_fpm(
    pool: &sqlx::SqlitePool,
    running_fpm: Arc<RwLock<HashMap<String, php::RunningFpm>>>,
) {
    let mut versions = match db::get_distinct_php_versions(pool).await {
        Ok(v) => v,
        Err(e) => {
            error!("[Startup] Failed to get PHP versions: {}", e);
            return;
        }
    };

    // Always include default PHP version (for phpinfo.dev.localhost)
    if let Ok(default_version) = db::get_default_php_version(pool).await {
        if !versions.contains(&default_version) {
            versions.push(default_version);
        }
    }

    if versions.is_empty() {
        info!("[Startup] No PHP versions to start");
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

/// Starts datastore services with auto_start=true.
/// Public for use by mode manager.
pub async fn start_datastore_services(
    app: &tauri::AppHandle,
    pool: &sqlx::SqlitePool,
    running_services: Arc<RwLock<HashMap<String, datastore::RunningService>>>,
    service_logs: Arc<std::sync::RwLock<HashMap<String, VecDeque<String>>>>,
    startup_errors: Arc<RwLock<HashMap<String, serde_json::Value>>>,
) {
    // Clear previous startup errors
    startup_errors.write().await.clear();

    let services = match datastore::get_auto_start_services(pool).await {
        Ok(s) => s,
        Err(e) => {
            error!("[Startup] Failed to get auto-start services: {}", e);
            return;
        }
    };

    if services.is_empty() {
        info!("[Startup] No datastore services to start");
        return;
    }

    info!(
        "[Startup] Starting {} datastore service(s): {:?}",
        services.len(),
        services.iter().map(|s| &s.id).collect::<Vec<_>>()
    );

    // Start all services in parallel
    let handles: Vec<_> = services
        .into_iter()
        .map(|service| {
            let app = app.clone();
            let pool = pool.clone();
            let running = running_services.clone();
            let logs = service_logs.clone();
            let errors = startup_errors.clone();
            let service_id = service.id.clone();
            tokio::spawn(async move {
                if let Err(e) =
                    datastore::manager::start_service(&app, &pool, &service, running, logs).await
                {
                    error!("[Startup] {} failed: {}", service_id, e);
                    // Store error for frontend (serialized for i18n)
                    if let Ok(json) = serde_json::to_value(&e) {
                        errors.write().await.insert(service_id, json);
                    }
                }
            })
        })
        .collect();

    // Wait for all to complete
    for handle in handles {
        let _ = handle.await;
    }
}
