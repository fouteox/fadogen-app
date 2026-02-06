mod domain;
mod error;
mod infrastructure;
mod shared;

// Re-export infrastructure modules for backward compatibility during migration
pub use infrastructure::db;
pub use infrastructure::paths;
pub use infrastructure::pid;

// Re-export domain modules
#[allow(unused_imports)]
pub use domain::{dns, vps};
#[allow(unused_imports)]
pub use shared::types;

// Use domain services
use domain::blob;
use domain::ide;
use domain::identity;
use domain::integrations;
use domain::projects;
use domain::services::{bun, caddy, cloudflared, composer, datastore, garage, mailpit, mode, node, php, reverb, traefik, typesense, BunMetadata, ComposerMetadata, GarageMetadata, NodeMetadata, PhpVersionMeta, ReverbMetadata, RunningGarage, RunningMailpit, RunningReverb, RunningTunnel, RunningTypesense, ServicesMetadata, TypesenseMetadata};
use domain::settings;
use domain::shell;
use domain::teams;

use caddy::RunningCaddy;
use infrastructure::bundled;
use php::RunningFpm;
use projects::WatcherHandle;
use sqlx::SqlitePool;
use std::collections::{HashMap, VecDeque};
use std::process::Child;
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::RwLock;

/// Maximum number of log lines to keep in buffer.
const MAX_LOG_LINES: usize = 100;

/// Application state shared across commands.
pub struct AppState {
    pub db: SqlitePool,
    pub project_service: projects::ProjectService,
    pub running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    pub running_caddy: Arc<RwLock<Option<RunningCaddy>>>,
    /// Serialized AppError for startup errors (JSON value for i18n).
    pub caddy_startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    /// Buffer of recent Caddy log lines for frontend retrieval.
    pub caddy_logs: Arc<std::sync::RwLock<VecDeque<String>>>,
    /// Running Mailpit email server.
    pub running_mailpit: Arc<RwLock<Option<RunningMailpit>>>,
    /// Serialized AppError for Mailpit startup errors (JSON value for i18n).
    pub mailpit_startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    /// Buffer of recent Mailpit log lines for frontend retrieval.
    pub mailpit_logs: Arc<std::sync::RwLock<VecDeque<String>>>,
    pub directory_watchers: Arc<RwLock<HashMap<String, WatcherHandle>>>,
    /// Cached PHP metadata from server (fetched at startup).
    pub php_metadata: Arc<RwLock<Option<HashMap<String, PhpVersionMeta>>>>,
    /// Cached Composer metadata from server.
    pub composer_metadata: Arc<RwLock<Option<ComposerMetadata>>>,
    /// Cached Node.js metadata from server.
    pub node_metadata: Arc<RwLock<Option<HashMap<String, NodeMetadata>>>>,
    /// Cached Bun metadata from GitHub.
    pub bun_metadata: Arc<RwLock<Option<BunMetadata>>>,
    /// Running datastore services (databases & caches).
    pub running_services: Arc<RwLock<HashMap<String, datastore::RunningService>>>,
    /// Cached services metadata from server.
    pub services_metadata: Arc<RwLock<Option<ServicesMetadata>>>,
    /// Buffer of recent service log lines for frontend retrieval.
    pub service_logs: Arc<std::sync::RwLock<HashMap<String, VecDeque<String>>>>,
    /// Startup errors for datastore services (serialized for i18n).
    pub datastore_startup_errors: Arc<RwLock<HashMap<String, serde_json::Value>>>,
    /// Whether Traefik container is running (Docker mode).
    pub traefik_running: Arc<RwLock<bool>>,
    /// Buffer of recent Traefik log lines for frontend retrieval.
    pub traefik_logs: Arc<std::sync::RwLock<VecDeque<String>>>,
    /// Process handle for `docker logs -f` (Traefik log streaming).
    pub traefik_log_process: Arc<RwLock<Option<Child>>>,
    /// Running Reverb WebSocket server.
    pub running_reverb: Arc<RwLock<Option<RunningReverb>>>,
    /// Serialized AppError for Reverb startup errors (JSON value for i18n).
    pub reverb_startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    /// Buffer of recent Reverb log lines for frontend retrieval.
    pub reverb_logs: Arc<std::sync::RwLock<VecDeque<String>>>,
    /// Cached Reverb metadata from server.
    pub reverb_metadata: Arc<RwLock<Option<ReverbMetadata>>>,
    /// Running Garage S3 server.
    pub running_garage: Arc<RwLock<Option<RunningGarage>>>,
    /// Serialized AppError for Garage startup errors (JSON value for i18n).
    pub garage_startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    /// Buffer of recent Garage log lines for frontend retrieval.
    pub garage_logs: Arc<std::sync::RwLock<VecDeque<String>>>,
    /// Cached Garage metadata from server.
    pub garage_metadata: Arc<RwLock<Option<GarageMetadata>>>,
    /// Running Typesense search server.
    pub running_typesense: Arc<RwLock<Option<RunningTypesense>>>,
    /// Serialized AppError for Typesense startup errors (JSON value for i18n).
    pub typesense_startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    /// Buffer of recent Typesense log lines for frontend retrieval.
    pub typesense_logs: Arc<std::sync::RwLock<VecDeque<String>>>,
    /// Cached Typesense metadata from server.
    pub typesense_metadata: Arc<RwLock<Option<TypesenseMetadata>>>,
    /// Running cloudflared tunnels (project_id -> RunningTunnel).
    pub running_tunnels: Arc<RwLock<HashMap<String, RunningTunnel>>>,
}

/// Performs graceful shutdown of all managed processes.
fn shutdown_processes(app_handle: &tauri::AppHandle) {
    let state = app_handle.state::<AppState>();
    tauri::async_runtime::block_on(async {
        // Stop Traefik if running (Docker mode)
        if *state.traefik_running.read().await {
            let _ = traefik::stop_traefik(app_handle).await;
        }

        // Stop all native services in parallel
        tokio::join!(
            php::stop_all_fpm_internal(state.running_fpm.clone()),
            caddy::stop_caddy_internal(state.running_caddy.clone()),
            mailpit::stop_mailpit_internal(state.running_mailpit.clone()),
            reverb::stop_reverb_internal(state.running_reverb.clone()),
            garage::stop_garage_internal(state.running_garage.clone()),
            typesense::stop_typesense_internal(state.running_typesense.clone()),
            datastore::stop_all_services(state.running_services.clone()),
            cloudflared::stop_all_tunnels_internal(state.running_tunnels.clone()),
        );
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(
            tauri_plugin_log::Builder::new()
                .targets([
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Webview),
                ])
                // Application logs: DEBUG and above
                .level(log::LevelFilter::Debug)
                // Filter noisy dependencies to WARN only
                .level_for("h2", log::LevelFilter::Warn)
                .level_for("hyper", log::LevelFilter::Warn)
                .level_for("hyper_util", log::LevelFilter::Warn)
                .level_for("tracing", log::LevelFilter::Warn)
                .level_for("rustls", log::LevelFilter::Warn)
                .level_for("reqwest", log::LevelFilter::Warn)
                .level_for("tao", log::LevelFilter::Warn)
                .level_for("sqlx", log::LevelFilter::Warn)
                .build(),
        )
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_os::init())
        .setup(|app| {
            // Initialize paths using Tauri's path resolver (respects sandbox)
            paths::init_app_data_dir(app.handle())
                .expect("Failed to initialize app data directory");

            log::info!(
                "[App] Data directory: {}",
                paths::app_data_dir().unwrap().display()
            );

            // Clean up orphan processes from previous crashes/unclean shutdowns
            log::info!("[App] Checking for orphan processes...");
            match pid::cleanup_orphan_processes() {
                Ok(cleaned) if !cleaned.is_empty() => {
                    log::info!("[App] Cleaned up orphan processes: {:?}", cleaned);
                }
                Ok(_) => {
                    log::debug!("[App] No orphan processes found");
                }
                Err(e) => {
                    log::warn!("[App] Orphan cleanup failed: {}", e);
                }
            }

            // Detect bundled versions from resources
            let bundled_php = bundled::detect_bundled_php(app.handle())
                .expect("Failed to detect bundled PHP version");
            let bundled_node = bundled::detect_bundled_node(app.handle())
                .expect("Failed to detect bundled Node.js version");

            log::info!(
                "[App] Detected bundled versions: PHP {}, Node.js {}",
                bundled_php,
                bundled_node
            );

            let pool = tauri::async_runtime::block_on(db::init())
                .expect("Failed to initialize database");

            // Extract bundled PHP, Caddy, Node.js, and cloudflared in parallel
            let (php_result, caddy_result, node_result, cloudflared_result) = tauri::async_runtime::block_on(async {
                tokio::join!(
                    php::ensure_bundled_php_extracted(app.handle(), &pool, &bundled_php),
                    caddy::ensure_caddy_extracted(app.handle()),
                    node::ensure_bundled_node_extracted(app.handle(), &pool, &bundled_node),
                    cloudflared::ensure_cloudflared_extracted(app.handle())
                )
            });
            php_result.expect("Failed to extract bundled PHP");
            caddy_result.expect("Failed to extract bundled Caddy");
            node_result.expect("Failed to extract bundled Node.js");
            cloudflared_result.expect("Failed to extract bundled cloudflared");

            // Extract bundled Composer (requires PHP to be available)
            tauri::async_runtime::block_on(
                composer::ensure_bundled_composer_extracted(app.handle(), &pool),
            )
            .expect("Failed to extract bundled Composer");

            let directory_watchers = Arc::new(RwLock::new(HashMap::new()));

            // Create project service for reuse
            let project_service = projects::ProjectService::new(pool.clone());

            // Cleanup missing projects and watched directories before restoring watchers
            let (cleaned_dirs, cleaned_projects) = tauri::async_runtime::block_on(async {
                let dirs = project_service.cleanup_missing_watched_directories().await.unwrap_or(0);
                let projects = project_service.cleanup_missing_projects().await.unwrap_or(0);
                (dirs, projects)
            });
            if cleaned_dirs > 0 || cleaned_projects > 0 {
                log::info!(
                    "[App] Cleanup: {} watched directories, {} projects removed",
                    cleaned_dirs,
                    cleaned_projects
                );
            }

            let caddy_startup_error = Arc::new(RwLock::new(None));
            let caddy_logs = Arc::new(std::sync::RwLock::new(VecDeque::with_capacity(MAX_LOG_LINES)));
            let mailpit_startup_error = Arc::new(RwLock::new(None));
            let mailpit_logs = Arc::new(std::sync::RwLock::new(VecDeque::with_capacity(MAX_LOG_LINES)));
            let traefik_logs = Arc::new(std::sync::RwLock::new(VecDeque::with_capacity(MAX_LOG_LINES)));
            let reverb_startup_error = Arc::new(RwLock::new(None));
            let reverb_logs = Arc::new(std::sync::RwLock::new(VecDeque::with_capacity(MAX_LOG_LINES)));
            let garage_startup_error = Arc::new(RwLock::new(None));
            let garage_logs = Arc::new(std::sync::RwLock::new(VecDeque::with_capacity(MAX_LOG_LINES)));
            let typesense_startup_error = Arc::new(RwLock::new(None));
            let typesense_logs = Arc::new(std::sync::RwLock::new(VecDeque::with_capacity(MAX_LOG_LINES)));

            app.manage(AppState {
                db: pool.clone(),
                project_service,
                running_fpm: Arc::new(RwLock::new(HashMap::new())),
                running_caddy: Arc::new(RwLock::new(None)),
                caddy_startup_error: caddy_startup_error.clone(),
                caddy_logs: caddy_logs.clone(),
                running_mailpit: Arc::new(RwLock::new(None)),
                mailpit_startup_error: mailpit_startup_error.clone(),
                mailpit_logs: mailpit_logs.clone(),
                directory_watchers: directory_watchers.clone(),
                php_metadata: Arc::new(RwLock::new(None)),
                composer_metadata: Arc::new(RwLock::new(None)),
                node_metadata: Arc::new(RwLock::new(None)),
                bun_metadata: Arc::new(RwLock::new(None)),
                running_services: Arc::new(RwLock::new(HashMap::new())),
                services_metadata: Arc::new(RwLock::new(None)),
                service_logs: Arc::new(std::sync::RwLock::new(HashMap::new())),
                datastore_startup_errors: Arc::new(RwLock::new(HashMap::new())),
                traefik_running: Arc::new(RwLock::new(false)),
                traefik_logs,
                traefik_log_process: Arc::new(RwLock::new(None)),
                running_reverb: Arc::new(RwLock::new(None)),
                reverb_startup_error,
                reverb_logs,
                reverb_metadata: Arc::new(RwLock::new(None)),
                running_garage: Arc::new(RwLock::new(None)),
                garage_startup_error,
                garage_logs,
                garage_metadata: Arc::new(RwLock::new(None)),
                running_typesense: Arc::new(RwLock::new(None)),
                typesense_startup_error,
                typesense_logs,
                typesense_metadata: Arc::new(RwLock::new(None)),
                running_tunnels: Arc::new(RwLock::new(HashMap::new())),
            });

            // Setup Ctrl+C handler for graceful shutdown (especially useful during dev)
            let app_handle_for_ctrlc = app.handle().clone();
            if let Err(e) = ctrlc::set_handler(move || {
                log::info!("[App] Received Ctrl+C, shutting down...");
                shutdown_processes(&app_handle_for_ctrlc);
                std::process::exit(0);
            }) {
                log::warn!("[App] Failed to set Ctrl+C handler: {}", e);
            }

            // Restore watchers for existing watched directories
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                projects::restore_watchers_on_startup(
                    &app_handle,
                    directory_watchers,
                )
                .await;
            });

            // Setup shell integration (non-blocking)
            if let Err(e) = shell::setup_on_startup() {
                log::warn!("[App] Shell integration setup failed: {}", e);
            }

            // Auto-start Caddy and PHP-FPM services
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                domain::services::auto_start_services(&app_handle).await;
            });

            // Fetch metadata in background (last, non-blocking)
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                domain::services::fetch_all_metadata(&app_handle).await;
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            // On macOS, closing the window doesn't quit the app by default.
            // Force quit to ensure RunEvent::Exit is triggered for cleanup.
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                window.app_handle().exit(0);
            }
        })
        .invoke_handler(tauri::generate_handler![
            // PHP commands
            php::list_php_versions,
            php::get_default_php_version,
            php::set_default_php_version,
            php::start_php_fpm,
            php::stop_php_fpm,
            php::stop_all_php_fpm,
            php::get_php_fpm_status,
            // PHP download commands
            php::download_php_version,
            php::update_php_version,
            php::remove_php_version,
            php::get_available_php_versions,
            // PHP config commands
            php::get_php_config,
            php::update_php_config,
            php::open_php_config_dir,
            // Caddy commands
            caddy::start_caddy,
            caddy::stop_caddy,
            caddy::reload_caddy,
            caddy::get_caddy_status,
            caddy::get_caddy_logs,
            caddy::reconcile_project,
            caddy::reconcile_all_projects,
            caddy::get_pki_status,
            caddy::setup_pki,
            // Mode commands
            mode::get_mode_status,
            mode::switch_dev_mode,
            mode::check_docker_available,
            // Mailpit commands
            mailpit::get_mailpit_status,
            mailpit::get_mailpit_logs,
            mailpit::clear_mailpit_logs,
            // Reverb commands
            reverb::get_reverb_status,
            reverb::install_reverb,
            reverb::remove_reverb,
            reverb::start_reverb,
            reverb::stop_reverb,
            reverb::update_reverb_config,
            reverb::get_reverb_logs,
            reverb::clear_reverb_logs,
            reverb::check_reverb_update,
            reverb::update_reverb,
            reverb::refresh_reverb_metadata,
            // Garage commands
            garage::get_garage_status,
            garage::install_garage,
            garage::remove_garage,
            garage::start_garage,
            garage::stop_garage,
            garage::update_garage_config,
            garage::get_garage_logs,
            garage::clear_garage_logs,
            garage::check_garage_update,
            garage::update_garage,
            garage::refresh_garage_metadata,
            // Typesense commands
            typesense::get_typesense_status,
            typesense::install_typesense,
            typesense::remove_typesense,
            typesense::start_typesense,
            typesense::stop_typesense,
            typesense::update_typesense_config,
            typesense::get_typesense_logs,
            typesense::clear_typesense_logs,
            typesense::check_typesense_update,
            typesense::update_typesense,
            typesense::refresh_typesense_metadata,
            // Traefik commands
            traefik::get_traefik_logs,
            // Composer commands
            composer::get_composer_info,
            composer::update_composer,
            // Node.js commands
            node::list_node_versions,
            node::get_default_node_version,
            node::set_default_node_version,
            node::download_node_version,
            node::update_node_version,
            node::remove_node_version,
            node::get_available_node_versions,
            // Bun commands
            bun::get_bun_info,
            bun::install_bun,
            bun::remove_bun,
            // Datastore commands (databases & caches)
            datastore::commands::list_services,
            datastore::commands::list_databases,
            datastore::commands::list_caches,
            datastore::commands::get_available_services,
            datastore::commands::refresh_services_metadata,
            datastore::commands::install_service,
            datastore::commands::update_service,
            datastore::commands::remove_service,
            datastore::commands::start_service,
            datastore::commands::stop_service,
            datastore::commands::restart_service,
            datastore::commands::update_service_config,
            datastore::commands::validate_service_port,
            datastore::commands::suggest_service_port,
            datastore::commands::get_service_logs,
            datastore::commands::clear_service_logs,
            datastore::commands::get_datastore_startup_errors,
            datastore::commands::clear_datastore_startup_error,
            datastore::commands::get_service_credentials,
            // Cloudflared tunnel commands
            cloudflared::start_quick_tunnel,
            cloudflared::stop_quick_tunnel,
            cloudflared::get_tunnel_status,
            cloudflared::get_all_tunnel_statuses,
            cloudflared::set_sharing_password,
            // Project commands
            projects::pick_and_watch_directory,
            projects::list_watched_directories,
            projects::remove_watched_directory,
            projects::list_projects,
            projects::get_project,
            projects::update_project,
            projects::delete_project,
            // Integration commands (credentials)
            integrations::save_credential,
            integrations::get_credential,
            integrations::has_credential,
            integrations::delete_credential,
            // IDE commands
            ide::detect_installed_ides,
            ide::open_in_ide,
            // Settings commands
            settings::get_settings,
            settings::update_settings,
            // Identity commands (age keys)
            identity::generate_age_key,
            identity::import_age_key,
            identity::has_age_key,
            identity::get_age_public_key,
            // Blob commands
            blob::create_user_blob,
            blob::get_user_blob,
            blob::update_user_blob,
            blob::has_user_blob,
            blob::import_user_blob_from_url,
            blob::import_user_blob_from_file,
            blob::pick_blob_file,
            blob::export_user_blob,
            // Blob sync metadata commands
            blob::get_blob_sync_status,
            blob::set_blob_sync_url,
            blob::update_blob_sync_metadata,
            // Team commands
            teams::create_team,
            teams::list_teams,
            teams::get_team,
            teams::update_team,
            teams::delete_team,
            teams::join_team,
            teams::sync_team,
            // Team member commands
            teams::add_member,
            teams::remove_member,
            teams::update_member_role,
            teams::update_member,
            // Team import/export
            teams::pick_and_join_team_from_file,
            teams::export_team_blob,
        ])
        .build(tauri::generate_context!())
        .expect("error building tauri application")
        .run(|app_handle, event| {
            // RunEvent::Exit is triggered for:
            // - Cmd+Q on macOS (sometimes - known issues exist)
            // - Alt+F4 on Windows
            // - app.exit() calls
            // - Last window closed (on Windows/Linux)
            //
            // Note: This may NOT be called for:
            // - kill -9 / SIGKILL
            // - System shutdown on Windows (known issue #14558)
            // - Some macOS quit scenarios (known issue #12978)
            //
            // PID files provide backup cleanup for these cases.
            if let tauri::RunEvent::Exit = event {
                log::info!("[App] Shutting down...");
                shutdown_processes(app_handle);
                log::info!("[App] Shutdown complete");
            }
        });
}
