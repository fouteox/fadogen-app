//! Service auto-start orchestration.
//!
//! Starts services based on the current development mode when the app launches.
//! - Native mode: Caddy, PHP-FPM, and datastore services
//! - Docker mode: Traefik container

use crate::domain::services::php::repository as php_repo;
use crate::domain::services::{
    caddy, datastore, garage, mailpit, mode, php, reverb, traefik, typesense,
};
use crate::domain::settings::repository::get_dev_mode;
use crate::domain::settings::DevMode;
use crate::error::AppError;
use crate::AppState;
use log::{error, info};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::RwLock;

/// Handles a startup error for a service: logs "already running" as info,
/// or logs the error and stores it as serialized JSON for frontend display.
async fn handle_startup_error(
    service_name: &str,
    error: AppError,
    startup_error: &RwLock<Option<serde_json::Value>>,
) {
    if error.is_already_running() {
        info!(
            "[Startup] {} already running, no action needed",
            service_name
        );
    } else {
        error!("[Startup] {} start failed: {}", service_name, error);
        *startup_error.write().await = serde_json::to_value(&error).ok();
    }
}

/// Starts services based on the current mode on application launch.
///
/// Errors are logged but don't crash the application.
pub async fn auto_start_services(app_handle: &tauri::AppHandle) {
    let state = app_handle.state::<AppState>();
    let pool = &state.db;

    // Get current mode from settings
    let current_mode = get_dev_mode(pool).await.unwrap_or_default();
    info!("[Startup] Current mode: {:?}", current_mode);

    // Only generate cert files (no trust store installation, no user dialog).
    // Trust store installation is handled by the frontend PKI setup dialog.
    if let Err(e) = caddy::pki::ensure_certs_generated() {
        error!("[Startup] PKI cert generation failed: {}", e);
    }

    // Ensure PHP has access to TLS certificates (MUST be before parallel service start)
    if let Err(e) = php::cacert::ensure_cacert() {
        error!("[Startup] Failed to create cacert.pem: {}", e);
    }
    if let Err(e) = php::cacert::ensure_spin_ca_in_cacert() {
        error!("[Startup] Failed to add Spin CA to cacert.pem: {}", e);
    }
    if let Err(e) = php::cacert::update_existing_php_ini_ssl() {
        error!("[Startup] Failed to update php.ini SSL config: {}", e);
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

/// Starts native mode services (Caddy, PHP-FPM, Mailpit, Reverb, Garage, Typesense, Datastore).
pub async fn start_native_services(app_handle: &tauri::AppHandle) {
    let state = app_handle.state::<AppState>();

    // Start Caddy, PHP-FPM, Mailpit, Reverb, Garage, Typesense, and Datastore in parallel (independent)
    let caddy_handle = {
        let app = app_handle.clone();
        let pool = state.db.clone();
        let running_caddy = state.caddy.running.clone();
        let caddy_startup_error = state.caddy.startup_error.clone();
        let caddy_logs = state.caddy.logs.clone();
        tokio::spawn(async move {
            start_caddy_services(app, &pool, running_caddy, caddy_startup_error, caddy_logs).await
        })
    };

    let php_handle = {
        let pool = state.db.clone();
        let running_fpm = state.php.running_fpm.clone();
        tokio::spawn(async move { start_php_fpm(&pool, running_fpm).await })
    };

    let mailpit_handle = {
        let app = app_handle.clone();
        let running_mailpit = state.mailpit.running.clone();
        let mailpit_startup_error = state.mailpit.startup_error.clone();
        let mailpit_logs = state.mailpit.logs.clone();
        tokio::spawn(async move {
            start_mailpit_service(app, running_mailpit, mailpit_startup_error, mailpit_logs).await
        })
    };

    let reverb_handle = {
        let app = app_handle.clone();
        let pool = state.db.clone();
        let running_reverb = state.reverb.running.clone();
        let reverb_startup_error = state.reverb.startup_error.clone();
        let reverb_logs = state.reverb.logs.clone();
        tokio::spawn(async move {
            start_reverb_service(
                app,
                &pool,
                running_reverb,
                reverb_startup_error,
                reverb_logs,
            )
            .await
        })
    };

    let garage_handle = {
        let app = app_handle.clone();
        let pool = state.db.clone();
        let running_garage = state.garage.running.clone();
        let garage_startup_error = state.garage.startup_error.clone();
        let garage_logs = state.garage.logs.clone();
        tokio::spawn(async move {
            start_garage_service(
                app,
                &pool,
                running_garage,
                garage_startup_error,
                garage_logs,
            )
            .await
        })
    };

    let typesense_handle = {
        let app = app_handle.clone();
        let pool = state.db.clone();
        let running_typesense = state.typesense.running.clone();
        let typesense_startup_error = state.typesense.startup_error.clone();
        let typesense_logs = state.typesense.logs.clone();
        tokio::spawn(async move {
            start_typesense_service(
                app,
                &pool,
                running_typesense,
                typesense_startup_error,
                typesense_logs,
            )
            .await
        })
    };

    let datastore_handle = {
        let app = app_handle.clone();
        let pool = state.db.clone();
        let running_services = state.datastore.running_services.clone();
        let service_logs = state.datastore.service_logs.clone();
        let startup_errors = state.datastore.startup_errors.clone();
        tokio::spawn(async move {
            start_datastore_services(&app, &pool, running_services, service_logs, startup_errors)
                .await
        })
    };

    for (name, handle) in [
        ("Caddy", caddy_handle),
        ("PHP-FPM", php_handle),
        ("Mailpit", mailpit_handle),
        ("Reverb", reverb_handle),
        ("Garage", garage_handle),
        ("Typesense", typesense_handle),
        ("Datastore", datastore_handle),
    ] {
        if let Err(e) = handle.await {
            error!("[Startup] {} task panicked: {}", name, e);
        }
    }

    // Add Caddy's intermediate CA to cacert.pem (Caddy generates it on first start)
    // PHP reads cacert.pem on each cURL request, so this works even though PHP-FPM is already running
    if let Err(e) = php::cacert::ensure_caddy_intermediate_in_cacert() {
        error!("[Startup] Failed to add Caddy intermediate CA: {}", e);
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
    caddy_logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
) {
    *caddy_startup_error.write().await = None;

    if let Err(e) = caddy::start_caddy_internal(app, pool, running_caddy, caddy_logs).await {
        handle_startup_error("Caddy", e, &caddy_startup_error).await;
    }
}

/// Starts PHP-FPM for all versions used by projects plus the default version.
/// Public for use by mode manager.
pub async fn start_php_fpm(
    pool: &sqlx::SqlitePool,
    running_fpm: Arc<RwLock<HashMap<String, php::RunningFpm>>>,
) {
    let versions = match php_repo::get_php_versions_for_fpm(pool).await {
        Ok(v) => v,
        Err(e) => {
            error!("[Startup] Failed to get PHP versions: {}", e);
            return;
        }
    };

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

/// Starts Mailpit and stores any error for frontend display.
async fn start_mailpit_service(
    app: tauri::AppHandle,
    running_mailpit: Arc<RwLock<Option<mailpit::RunningMailpit>>>,
    mailpit_startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    mailpit_logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
) {
    *mailpit_startup_error.write().await = None;

    if let Err(e) = mailpit::start_mailpit_internal(app, running_mailpit, mailpit_logs).await {
        handle_startup_error("Mailpit", e, &mailpit_startup_error).await;
    }
}

/// Starts Reverb if installed and auto_start is enabled.
async fn start_reverb_service(
    app: tauri::AppHandle,
    pool: &sqlx::SqlitePool,
    running_reverb: Arc<RwLock<Option<reverb::RunningReverb>>>,
    reverb_startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    reverb_logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
) {
    *reverb_startup_error.write().await = None;

    // Check if Reverb should auto-start
    match reverb::repository::should_auto_start(pool).await {
        Ok(true) => {} // Continue to start
        Ok(false) => {
            info!("[Startup] Reverb installed but auto_start=false, skipping");
            return;
        }
        Err(_) => return,
    }

    if get_dev_mode(pool).await.unwrap_or_default() != DevMode::Native {
        info!("[Startup] Mode is no longer Native, skipping Reverb start");
        return;
    }

    if let Err(e) = reverb::start_reverb_internal(app, pool, running_reverb, reverb_logs).await {
        handle_startup_error("Reverb", e, &reverb_startup_error).await;
    }
}

/// Starts Garage if installed and auto_start is enabled.
async fn start_garage_service(
    app: tauri::AppHandle,
    pool: &sqlx::SqlitePool,
    running_garage: Arc<RwLock<Option<garage::RunningGarage>>>,
    garage_startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    garage_logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
) {
    *garage_startup_error.write().await = None;

    // Check if Garage should auto-start
    match garage::repository::should_auto_start(pool).await {
        Ok(true) => {} // Continue to start
        Ok(false) => {
            info!("[Startup] Garage installed but auto_start=false, skipping");
            return;
        }
        Err(_) => return,
    }

    // Get config to check initialization status
    let config = match garage::repository::get_config(pool).await {
        Ok(Some(c)) => c,
        _ => return,
    };

    if get_dev_mode(pool).await.unwrap_or_default() != DevMode::Native {
        info!("[Startup] Mode is no longer Native, skipping Garage start");
        return;
    }

    if let Err(e) = garage::start_garage_internal(app, pool, running_garage, garage_logs).await {
        if e.is_already_running() {
            info!("[Startup] Garage already running, no action needed");
        } else {
            error!("[Startup] Garage start failed: {}", e);
            *garage_startup_error.write().await = serde_json::to_value(&e).ok();
            return;
        }
    }

    // Initialize cluster if needed (first start)
    if !config.is_initialized {
        if let Err(e) = garage::initializer::initialize_cluster().await {
            error!("[Startup] Garage cluster initialization failed: {}", e);
            *garage_startup_error.write().await = serde_json::to_value(&e).ok();
        } else {
            // Mark as initialized
            if let Err(e) = garage::repository::mark_initialized(pool).await {
                error!("[Startup] Failed to mark Garage as initialized: {}", e);
            }
        }
    }
}

/// Starts Typesense if installed and auto_start is enabled.
async fn start_typesense_service(
    app: tauri::AppHandle,
    pool: &sqlx::SqlitePool,
    running_typesense: Arc<RwLock<Option<typesense::RunningTypesense>>>,
    typesense_startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    typesense_logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
) {
    *typesense_startup_error.write().await = None;

    // Check if Typesense should auto-start
    match typesense::repository::should_auto_start(pool).await {
        Ok(true) => {} // Continue to start
        Ok(false) => {
            info!("[Startup] Typesense installed but auto_start=false, skipping");
            return;
        }
        Err(_) => return,
    }

    if get_dev_mode(pool).await.unwrap_or_default() != DevMode::Native {
        info!("[Startup] Mode is no longer Native, skipping Typesense start");
        return;
    }

    if let Err(e) =
        typesense::start_typesense_internal(app, pool, running_typesense, typesense_logs).await
    {
        handle_startup_error("Typesense", e, &typesense_startup_error).await;
    }
}

/// Starts datastore services with auto_start=true.
/// Public for use by mode manager.
pub async fn start_datastore_services(
    app: &tauri::AppHandle,
    pool: &sqlx::SqlitePool,
    running_services: Arc<RwLock<HashMap<String, datastore::RunningService>>>,
    service_logs: Arc<parking_lot::RwLock<HashMap<String, VecDeque<String>>>>,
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
                    if e.is_already_running() {
                        info!("[Startup] {} already running, no action needed", service_id);
                    } else {
                        error!("[Startup] {} failed: {}", service_id, e);
                        if let Ok(json) = serde_json::to_value(&e) {
                            errors.write().await.insert(service_id, json);
                        }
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
