//! Service auto-start orchestration.
//!
//! Starts the local services when the app launches. The native services,
//! the Proxy local, PHP-FPM, Mailpit, the singletons and the datastore
//! services, run in either mode (ADR 0025); the Container mode adds the
//! reconciliation of the project pods in the Machine.

mod singletons;

use crate::AppState;
use crate::domain::projects::DevMode;
use crate::domain::services::error::ServiceError;
use crate::domain::services::php::repository as php_repo;
use crate::domain::services::{caddy, datastore, mailpit, php};
use crate::error::AppError;
use crate::shared::event_emitter::EventEmitter;
use log::{error, info};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use tokio::sync::RwLock;

mod tasks;

mod reconciliation;
pub(crate) use reconciliation::{ReconcileDriver, reconcile_container_workloads};

/// Handles a startup error for a service: logs "already running" as info,
/// or logs the error and stores it as serialized JSON for frontend display.
async fn handle_startup_error(
    service_name: &str,
    error: ServiceError,
    startup_error: &RwLock<Option<serde_json::Value>>,
) {
    if error.is_already_running() {
        info!(
            "[Startup] {} already running, no action needed",
            service_name
        );
    } else {
        error!("[Startup] {} start failed: {}", service_name, error);
        let app_error: AppError = error.into();
        *startup_error.write().await = serde_json::to_value(&app_error).ok();
    }
}

/// Starts services based on the current mode on application launch.
///
/// Errors are logged but don't crash the application.
pub async fn auto_start_services(state: &AppState) {
    #[cfg(unix)]
    if let Err(error) = state.projects.processes.session().await {
        log::warn!("Could not recover project processes: {error}");
    }
    // A relaunch after a half-committed PHP default change or removal
    // lost the in-memory debt: the marker and the pinned rows are derived
    // back from the persisted state, in every mode, before anything
    // resolves a PHP version (review of PR #63).
    crate::commands::services::php::repair_php_default_state(state).await;

    // Only generate cert files (no trust store installation, no user dialog).
    // Trust store installation is handled by the frontend PKI setup dialog.
    if let Err(e) = caddy::pki::ensure_certs_generated() {
        error!("[Startup] PKI cert generation failed: {}", e);
    }

    // Add Fadogen CA and SSL config to cacert.pem (base cacert.pem extracted in Phase 1)
    if let Err(e) = php::cacert::ensure_fadogen_ca_in_cacert() {
        error!("[Startup] Failed to add Fadogen CA to cacert.pem: {}", e);
    }
    if let Err(e) = php::cacert::update_existing_php_ini_ssl() {
        error!("[Startup] Failed to update php.ini SSL config: {}", e);
    }

    info!("[Startup] Starting native services...");
    {
        // The Proxy local renders every project in its own mode, so it
        // starts under the lock: a gesture racing this launch must not
        // leave it on the losing rendering. The other natives read no
        // project at all and start outside, where a slow datastore
        // readiness cannot queue a user's gesture behind it.
        let _mode_guard = state.mode_switch_lock.lock().await;
        // A tunnel Caddyfile can survive a kill of the app, and the shared
        // projects/* import would serve its php_fastcgi block for a project
        // that now runs in a pod (ADR 0025). Only the container projects'
        // files are swept: a native project's tunnel file is stale but
        // harmless, and nothing else remembers it.
        sweep_container_tunnel_caddyfiles(state).await;
        start_caddy_services(state.emitter.clone(), &state.db, &state.caddy).await;
    }
    // Every native runs whatever the projects' modes are (ADR 0025): none of
    // them stops for a mode, so the launch starts the same local stack every
    // time. The proxy above is already up; its start here is the guarded
    // no-op of a running Caddy.
    start_native_services(state).await;

    // A native project with Octane on is served by its own server, which
    // runs on the natives above (ADR 0028). Each start holds the mode lock,
    // so that no gesture moves its project into a pod meanwhile.
    crate::commands::services::native_octane::start_all_native_octane(state).await;

    // The Machine is only touched when a project actually runs in it: an app
    // with no container project never boots a VM (ADR 0025).
    reconcile_container_workloads(state, ReconcileDriver::Startup).await;

    info!("[Startup] Auto-start complete");
}

/// Removes the tunnel Caddyfile of every CONTAINER project: its php_fastcgi
/// block would be imported beside the project's own `reverse_proxy` one and
/// serve the project's hostname from a PHP-FPM that does not run it
/// (ADR 0025). An unreadable listing sweeps nothing, the next gesture on
/// the project rewrites its files anyway.
async fn sweep_container_tunnel_caddyfiles(state: &AppState) {
    let projects = match state.projects.service.list_projects().await {
        Ok(projects) => projects,
        Err(e) => {
            log::warn!("[Startup] Projects not listed, the tunnel Caddyfiles stay: {e}");
            return;
        }
    };
    for project in projects.iter().filter(|p| p.mode == DevMode::Container) {
        if let Err(e) = caddy::remove_tunnel_caddyfile(project) {
            log::warn!(
                "[Startup] Tunnel Caddyfile of {} not removed: {e}",
                project.name
            );
        }
    }
}

/// Starts native mode services (Caddy, PHP-FPM, Mailpit, Reverb, Garage, Typesense, Datastore).
pub async fn start_native_services(state: &AppState) {
    let emitter = &state.emitter;

    // Start Caddy, PHP-FPM, Mailpit, Reverb, Garage, Typesense, and Datastore in parallel (independent)
    let caddy_handle = {
        let emitter = emitter.clone();
        let pool = state.db.clone();
        let caddy = state.caddy.clone();
        tokio::spawn(async move { start_caddy_services(emitter, &pool, &caddy).await })
    };

    let php_handle = {
        let pool = state.db.clone();
        let running_fpm = state.php.running_fpm.clone();
        tokio::spawn(async move { start_php_fpm(&pool, running_fpm).await })
    };

    let mailpit_handle = {
        let emitter = emitter.clone();
        let running_mailpit = state.mailpit.running.clone();
        let mailpit_startup_error = state.mailpit.startup_error.clone();
        let mailpit_logs = state.mailpit.logs.clone();
        tokio::spawn(async move {
            start_mailpit_service(
                emitter,
                running_mailpit,
                mailpit_startup_error,
                mailpit_logs,
            )
            .await
        })
    };

    let reverb_handle = {
        let emitter = emitter.clone();
        let pool = state.db.clone();
        let reverb = state.reverb.clone();
        tokio::spawn(async move { singletons::start_reverb(emitter, &pool, &reverb).await })
    };

    let garage_handle = {
        let emitter = emitter.clone();
        let pool = state.db.clone();
        let garage = state.garage.clone();
        tokio::spawn(async move { singletons::start_garage(emitter, &pool, &garage).await })
    };

    let typesense_handle = {
        let emitter = emitter.clone();
        let pool = state.db.clone();
        let typesense = state.typesense.clone();
        tokio::spawn(async move { singletons::start_typesense(emitter, &pool, &typesense).await })
    };

    let datastore_handle = {
        let emitter = emitter.clone();
        let pool = state.db.clone();
        let running_services = state.datastore.running_services.clone();
        let service_logs = state.datastore.service_logs.clone();
        let startup_errors = state.datastore.startup_errors.clone();
        tokio::spawn(async move {
            start_datastore_services(
                &emitter,
                &pool,
                running_services,
                service_logs,
                startup_errors,
            )
            .await
        })
    };

    tasks::join_startup_tasks(
        [
            ("Caddy", caddy_handle),
            ("PHP-FPM", php_handle),
            ("Mailpit", mailpit_handle),
            ("Reverb", reverb_handle),
            ("Garage", garage_handle),
            ("Typesense", typesense_handle),
            ("Datastore", datastore_handle),
        ],
        |name, error| error!("[Startup] {name} task failed: {error}"),
    )
    .await;

    // Add Caddy's intermediate CA to cacert.pem (Caddy generates it on first start)
    // PHP reads cacert.pem on each cURL request, so this works even though PHP-FPM is already running
    if let Err(e) = php::cacert::ensure_caddy_intermediate_in_cacert() {
        error!("[Startup] Failed to add Caddy intermediate CA: {}", e);
    }
}

/// Starts Caddy and stores any error for frontend display (serialized for i18n).
/// Public for use by mode manager.
pub async fn start_caddy_services(
    emitter: EventEmitter,
    pool: &sqlx::SqlitePool,
    caddy: &caddy::CaddyServiceState,
) {
    *caddy.startup_error.write().await = None;

    if let Err(e) = caddy::start_caddy_internal(emitter, pool, caddy).await {
        handle_startup_error("Caddy", e, &caddy.startup_error).await;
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
            (
                version,
                tokio::spawn(async move {
                    if let Err(e) = php::start_fpm_internal(&v, fpm).await {
                        error!("[Startup] PHP-FPM {} failed: {}", v, e);
                    }
                }),
            )
        })
        .collect();

    tasks::join_startup_tasks(handles, |name, error| {
        error!("[Startup] PHP-FPM {name} task failed: {error}")
    })
    .await;
}

/// Starts Mailpit and stores any error for frontend display.
///
/// A no-op when it already runs: Mailpit never stops for a mode gesture
/// (ADR 0025), so a switch back to the Native mode starts the natives with
/// it already up, and its ports would refuse a second process. The manual
/// command of the Mail page keeps answering `AlreadyRunning`, that is a
/// true answer to a user gesture, while this is the automatic path.
async fn start_mailpit_service(
    emitter: EventEmitter,
    running_mailpit: Arc<RwLock<Option<mailpit::RunningMailpit>>>,
    mailpit_startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    mailpit_logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
) {
    if running_mailpit.read().await.is_some() {
        info!("[Startup] Mailpit already running, nothing to start");
        return;
    }

    *mailpit_startup_error.write().await = None;

    if let Err(e) = mailpit::start_mailpit_internal(emitter, running_mailpit, mailpit_logs).await {
        handle_startup_error("Mailpit", e, &mailpit_startup_error).await;
    }
}

/// Starts datastore services with auto_start=true.
/// Public for use by mode manager.
pub async fn start_datastore_services(
    emitter: &EventEmitter,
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
            let emitter = emitter.clone();
            let pool = pool.clone();
            let running = running_services.clone();
            let logs = service_logs.clone();
            let errors = startup_errors.clone();
            (
                service.id.clone(),
                tokio::spawn(async move {
                    let service_id = &service.id;
                    if let Err(e) =
                        datastore::manager::start_service(&emitter, &pool, &service, running, logs)
                            .await
                    {
                        if e.is_already_running() {
                            info!("[Startup] {} already running, no action needed", service_id);
                        } else {
                            error!("[Startup] {} failed: {}", service_id, e);
                            let app_error: AppError = e.into();
                            if let Ok(json) = serde_json::to_value(&app_error) {
                                errors.write().await.insert(service.id, json);
                            }
                        }
                    }
                }),
            )
        })
        .collect();

    tasks::join_startup_tasks(handles, |name, error| {
        error!("[Startup] Datastore {name} task failed: {error}")
    })
    .await;
}
