mod domain;
mod error;
mod infrastructure;
mod shared;

pub use infrastructure::paths;
pub use infrastructure::pid;

use common::{RunningSingleton, ServiceMetadata, SingletonServiceState, MAX_LOG_LINES};
use domain::blob;
use domain::github;
use domain::ide;
use domain::identity;
use domain::integrations;
use domain::projects;
use domain::servers;
use domain::services::{
    bun, caddy, cloudflared, common, composer, datastore, garage, mailpit, mode, node, php, reverb,
    traefik, typesense, BunMetadata, ComposerMetadata, NodeMetadata, PhpVersionMeta, RunningTunnel,
    ServicesMetadata,
};
use domain::settings;
use domain::shell;
use domain::teams;
use teams::sync::state::SyncState;

use caddy::RunningCaddy;
use infrastructure::bundled;
use mailpit::RunningMailpit;
use php::RunningFpm;
use projects::WatcherHandle;
use shared::constants::events;
use sqlx::SqlitePool;
use std::collections::{HashMap, VecDeque};
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager};
use tokio::sync::RwLock;

static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

/// Application state shared across commands.
///
/// Uses `tokio::sync::RwLock` for data accessed in async contexts,
/// and `parking_lot::RwLock` for log buffers accessed from synchronous logger threads.
pub struct AppState {
    pub db: SqlitePool,
    pub projects: ProjectsState,
    pub php: PhpState,
    pub node: NodeState,
    pub caddy: SingletonServiceState<RunningCaddy, ()>,
    pub mailpit: SingletonServiceState<RunningMailpit, ()>,
    pub reverb: SingletonServiceState<RunningSingleton, ServiceMetadata>,
    pub garage: SingletonServiceState<RunningSingleton, ServiceMetadata>,
    pub typesense: SingletonServiceState<RunningSingleton, ServiceMetadata>,
    pub datastore: DatastoreState,
    pub traefik: TraefikState,
    pub tunnels: Arc<RwLock<HashMap<String, RunningTunnel>>>,
    pub sync: Arc<RwLock<Option<SyncState>>>,
    pub initial_minimize_pending: AtomicBool,
}

pub struct ProjectsState {
    pub service: projects::ProjectService,
    pub directory_watchers: Arc<RwLock<HashMap<String, WatcherHandle>>>,
}

pub struct PhpState {
    pub service: php::PhpService,
    pub running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    pub metadata: Arc<RwLock<Option<HashMap<String, PhpVersionMeta>>>>,
}

pub struct NodeState {
    pub service: node::NodeService,
    pub metadata: Arc<RwLock<Option<HashMap<String, NodeMetadata>>>>,
    pub bun_metadata: Arc<RwLock<Option<BunMetadata>>>,
    pub composer_metadata: Arc<RwLock<Option<ComposerMetadata>>>,
}

pub struct DatastoreState {
    pub service: datastore::DatastoreService,
    pub running_services: Arc<RwLock<HashMap<String, datastore::RunningService>>>,
    pub services_metadata: Arc<RwLock<Option<ServicesMetadata>>>,
    pub service_logs: Arc<parking_lot::RwLock<HashMap<String, VecDeque<String>>>>,
    pub startup_errors: Arc<RwLock<HashMap<String, serde_json::Value>>>,
}

pub struct TraefikState {
    pub running: Arc<RwLock<bool>>,
    pub logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
    pub log_process: Arc<RwLock<Option<Child>>>,
}

macro_rules! try_all {
    ($($result:expr),+ $(,)?) => { $($result?;)+ };
}

async fn detect_and_extract_bundled(pool: &SqlitePool) -> crate::error::Result<()> {
    let bundled_php = bundled::detect_bundled_php()?;
    let bundled_node = bundled::detect_bundled_node()?;

    log::info!(
        "[App] Detected bundled versions: PHP {}, Node.js {}",
        bundled_php,
        bundled_node
    );

    let (php_r, caddy_r, node_r, cf_r, shim_r, mp_r, comp_r) = tokio::join!(
        php::ensure_bundled_php_extracted(pool, &bundled_php),
        caddy::ensure_caddy_extracted(),
        node::ensure_bundled_node_extracted(pool, &bundled_node),
        cloudflared::ensure_cloudflared_extracted(),
        shell::ensure_spin_shim_extracted(),
        mailpit::ensure_mailpit_extracted(),
        composer::ensure_bundled_composer_extracted(pool),
    );
    try_all!(php_r, caddy_r, node_r, cf_r, shim_r, mp_r, comp_r);

    Ok(())
}

impl AppState {
    fn new(pool: SqlitePool) -> Self {
        let running_fpm = Arc::new(RwLock::new(HashMap::new()));
        let running_services = Arc::new(RwLock::new(HashMap::new()));
        let service_logs = Arc::new(parking_lot::RwLock::new(HashMap::new()));

        Self {
            db: pool.clone(),
            projects: ProjectsState {
                service: projects::ProjectService::new(pool.clone()),
                directory_watchers: Arc::new(RwLock::new(HashMap::new())),
            },
            php: PhpState {
                service: php::PhpService::new(pool.clone(), running_fpm.clone()),
                running_fpm,
                metadata: Arc::new(RwLock::new(None)),
            },
            node: NodeState {
                service: node::NodeService::new(pool.clone()),
                metadata: Arc::new(RwLock::new(None)),
                bun_metadata: Arc::new(RwLock::new(None)),
                composer_metadata: Arc::new(RwLock::new(None)),
            },
            caddy: SingletonServiceState::new(),
            mailpit: SingletonServiceState::new(),
            reverb: SingletonServiceState::new(),
            garage: SingletonServiceState::new(),
            typesense: SingletonServiceState::new(),
            datastore: DatastoreState {
                service: datastore::DatastoreService::new(
                    pool,
                    running_services.clone(),
                    service_logs.clone(),
                ),
                running_services,
                services_metadata: Arc::new(RwLock::new(None)),
                service_logs,
                startup_errors: Arc::new(RwLock::new(HashMap::new())),
            },
            traefik: TraefikState {
                running: Arc::new(RwLock::new(false)),
                logs: Arc::new(parking_lot::RwLock::new(VecDeque::with_capacity(
                    MAX_LOG_LINES,
                ))),
                log_process: Arc::new(RwLock::new(None)),
            },
            tunnels: Arc::new(RwLock::new(HashMap::new())),
            sync: Arc::new(RwLock::new(None)),
            initial_minimize_pending: AtomicBool::new(false),
        }
    }
}

fn spawn_deferred_init(app: &tauri::App, onboarding_completed: bool) {
    let state = app.state::<AppState>();
    let pool = state.db.clone();
    let project_service = state.projects.service.clone();
    let app_handle = app.handle().clone();

    // Task 1: Heavy init — extract binaries, setup shell, cleanup, start services
    tauri::async_runtime::spawn(async move {
        // Phase 1: Parallel orphan cleanup + binary extraction
        let (orphan_result, bundled_result) = tokio::join!(
            tokio::task::spawn_blocking(pid::cleanup_orphan_processes),
            detect_and_extract_bundled(&pool),
        );

        if let Err(e) = bundled_result {
            log::error!("[App] Fatal: failed to extract bundled binaries: {}", e);
            let _ = app_handle.emit(
                events::APP_FATAL_ERROR,
                format!("Failed to extract bundled binaries: {}", e),
            );
            return;
        }

        match orphan_result {
            Ok(Ok(cleaned)) if !cleaned.is_empty() => {
                log::info!("[App] Cleaned up orphan processes: {:?}", cleaned);
            }
            Ok(Err(e)) => log::warn!("[App] Orphan cleanup failed: {}", e),
            Err(e) => log::warn!("[App] Orphan cleanup task panicked: {}", e),
            _ => {}
        }

        // Phase 2: Depends on extraction being complete
        if let Err(e) = shell::setup_on_startup() {
            log::warn!("[App] Shell integration setup failed: {}", e);
        }

        let (cleaned_dirs, cleaned_projects) = tokio::join!(
            project_service.cleanup_missing_watched_directories(),
            project_service.cleanup_missing_projects(),
        );
        let cleaned_dirs = cleaned_dirs.unwrap_or_else(|e| {
            log::warn!("[App] Failed to clean watched directories: {}", e);
            0
        });
        let cleaned_projects = cleaned_projects.unwrap_or_else(|e| {
            log::warn!("[App] Failed to clean missing projects: {}", e);
            0
        });
        if cleaned_dirs > 0 || cleaned_projects > 0 {
            log::info!(
                "[App] Cleanup: {} watched directories, {} projects removed",
                cleaned_dirs,
                cleaned_projects
            );
        }

        // Phase 3: Auto-start services (only if onboarding is complete)
        if onboarding_completed {
            domain::services::auto_start_services(&app_handle).await;
            let _ = app_handle.emit(events::SERVICES_READY, ());
        } else {
            log::info!("[App] Onboarding not completed, skipping service auto-start");
        }
    });

    // Task 2: Restore directory watchers (independent, only if onboarding is complete)
    if onboarding_completed {
        let state = app.state::<AppState>();
        let directory_watchers = state.projects.directory_watchers.clone();
        let app_handle = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            projects::restore_watchers_on_startup(&app_handle, directory_watchers).await;
        });
    }

    // Task 3: Fetch metadata (independent)
    let app_handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        domain::services::fetch_all_metadata(&app_handle).await;
    });

    // Task 4: P2P sync startup (independent, only if onboarding is complete)
    if onboarding_completed {
        let state = app.state::<AppState>();
        let sync_state = state.sync.clone();
        let pool = state.db.clone();
        let app_handle = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            teams::sync::initialize_sync(app_handle, pool, sync_state).await;
        });
    }
}

/// Stops all running services and processes.
///
/// Exposed as async so the `CloseRequested` handler can call it from a spawned
/// task without blocking the UI thread. The synchronous `shutdown_processes`
/// wrapper exists for contexts that cannot be async (Ctrl+C, `RunEvent::Exit`).
async fn shutdown_processes_async(app_handle: &tauri::AppHandle) {
    let state = app_handle.state::<AppState>();

    // Stop P2P sync first
    if let Some(sync) = state.sync.write().await.take() {
        if let Err(e) = sync.stop().await {
            log::warn!("[App] Sync shutdown error: {}", e);
        }
    }

    if *state.traefik.running.read().await {
        let _ = traefik::stop_traefik(app_handle).await;
    }

    tokio::join!(
        php::stop_all_fpm_internal(state.php.running_fpm.clone()),
        caddy::stop_caddy_internal(state.caddy.running.clone()),
        mailpit::stop_mailpit_internal(state.mailpit.running.clone()),
        reverb::stop_reverb_internal(state.reverb.running.clone()),
        garage::stop_garage_internal(state.garage.running.clone()),
        typesense::stop_typesense_internal(state.typesense.running.clone()),
        datastore::stop_all_services(state.datastore.running_services.clone()),
        cloudflared::stop_all_tunnels_internal(state.tunnels.clone()),
    );
}

/// Suppresses Windows error dialog boxes (e.g. "taskkill.exe - Application Error")
/// that can appear when spawning processes during OS shutdown.
#[cfg(windows)]
fn suppress_error_dialogs() {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX,
    };
    // SAFETY: SetErrorMode is a Windows API that configures error dialog behavior.
    // Using SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX suppresses error dialogs
    // during shutdown when spawned processes fail. No memory safety concerns.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
    }
}

fn shutdown_processes(app_handle: &tauri::AppHandle) {
    #[cfg(windows)]
    if is_windows_session_ending() {
        log::info!("[App] Windows session ending, skipping process cleanup");
        suppress_error_dialogs();
        return;
    }
    tauri::async_runtime::block_on(shutdown_processes_async(app_handle));
}

fn show_main_window(app: &tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    let _ = app.set_dock_visibility(true);

    if let Some(window) = app.get_webview_window("main") {
        #[cfg(not(target_os = "macos"))]
        let _ = window.set_skip_taskbar(false);
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    } else {
        // Window was destroyed; recreate it from config.
        #[cfg(target_os = "linux")]
        if let Some(conf) = app.config().app.windows.first().cloned() {
            match tauri::WebviewWindowBuilder::from_config(app, &conf).and_then(|b| b.build()) {
                Ok(window) => {
                    let _ = window.set_focus();
                }
                Err(e) => log::error!("[App] Failed to recreate window: {e}"),
            }
        }
    }
}

#[tauri::command]
fn consume_initial_minimize(state: tauri::State<'_, AppState>) -> bool {
    state
        .initial_minimize_pending
        .swap(false, Ordering::Relaxed)
}

#[tauri::command]
async fn post_onboarding_init(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> error::Result<()> {
    let pool = state.db.clone();
    let watchers = state.projects.directory_watchers.clone();
    let sync_slot = state.sync.clone();

    tokio::join!(
        async {
            domain::services::auto_start_services(&app).await;
            let _ = app.emit(events::SERVICES_READY, ());
        },
        projects::restore_watchers_on_startup(&app, watchers),
        teams::sync::initialize_sync(app.clone(), pool, sync_slot),
    );

    Ok(())
}

#[cfg(windows)]
fn is_windows_session_ending() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
    // SAFETY: GetSystemMetrics is a read-only Windows API call. SM_SHUTTINGDOWN
    // returns a boolean metric with no memory safety implications.
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

/// Hides the window immediately, then shuts down services in the background and exits.
fn initiate_quit(app: &tauri::AppHandle) {
    if SHUTTING_DOWN.swap(true, Ordering::SeqCst) {
        return;
    }

    if let Some(window) = app.get_webview_window("main") {
        let _ = window.destroy();
    }
    #[cfg(target_os = "macos")]
    let _ = app.set_dock_visibility(false);

    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        shutdown_processes_async(&app_handle).await;
        app_handle.exit(0);
    });
}

#[cfg(not(target_os = "linux"))]
fn hide_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
        #[cfg(not(target_os = "macos"))]
        let _ = window.set_skip_taskbar(true);
    }
    #[cfg(target_os = "macos")]
    let _ = app.set_dock_visibility(false);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(
            tauri_plugin_log::Builder::new()
                .targets([tauri_plugin_log::Target::new(
                    tauri_plugin_log::TargetKind::Stdout,
                )])
                // Application logs: DEBUG and above
                .level(log::LevelFilter::Debug)
                // Filter noisy dependencies — only show ERRORs from iroh internals
                .level_for("h2", log::LevelFilter::Warn)
                .level_for("hyper", log::LevelFilter::Warn)
                .level_for("hyper_util", log::LevelFilter::Warn)
                .level_for("tracing", log::LevelFilter::Error)
                .level_for("rustls", log::LevelFilter::Warn)
                .level_for("reqwest", log::LevelFilter::Warn)
                .level_for("tao", log::LevelFilter::Warn)
                .level_for("sqlx", log::LevelFilter::Warn)
                .level_for("iroh", log::LevelFilter::Error)
                .level_for("iroh_gossip", log::LevelFilter::Error)
                .level_for("iroh_relay", log::LevelFilter::Error)
                .level_for("iroh_quinn", log::LevelFilter::Error)
                .level_for("iroh_quinn_proto", log::LevelFilter::Error)
                .level_for("tauri_plugin_updater", log::LevelFilter::Warn)
                .level_for("hickory_proto", log::LevelFilter::Error)
                .level_for("hickory_resolver", log::LevelFilter::Error)
                .level_for("netlink_packet_route", log::LevelFilter::Error)
                .level_for("portmapper", log::LevelFilter::Error)
                .level_for("igd_next", log::LevelFilter::Error)
                .level_for("i18n_embed", log::LevelFilter::Error)
                .level_for("keyring", log::LevelFilter::Error)
                .build(),
        )
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .plugin(tauri_plugin_http::init())
        .setup(|app| {
            paths::init_app_handle(app.handle()).expect("Failed to initialize app handle");
            paths::init_app_data_dir(app.handle())
                .expect("Failed to initialize app data directory");
            paths::init_resource_dir(app.handle())
                .expect("Failed to initialize resource directory");

            log::info!(
                "[App] Data directory: {}",
                paths::app_data_dir().unwrap().display()
            );
            log::info!(
                "[App] Resource directory: {}",
                paths::resolve_resource("resources")
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|e| format!("ERROR: {}", e))
            );

            let pool = tauri::async_runtime::block_on(infrastructure::db::init())
                .expect("Failed to initialize database");

            let startup_settings =
                tauri::async_runtime::block_on(settings::repository::get_settings(&pool))
                    .unwrap_or_default();
            let minimize_on_startup = startup_settings.minimize_on_startup;

            app.manage(AppState::new(pool));

            TrayIconBuilder::with_id("main")
                .icon(
                    app.default_window_icon()
                        .expect("Default window icon must be set in tauri.conf.json")
                        .clone(),
                )
                .icon_as_template(true)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "show" => show_main_window(app),
                    "quit" => initiate_quit(app),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle());
                    }
                })
                .build(app)?;
            if let Some(tray) = app.tray_by_id("main") {
                tray.set_visible(false)?;
            }

            let app_handle_for_ctrlc = app.handle().clone();
            if let Err(e) = ctrlc::set_handler(move || {
                if SHUTTING_DOWN.swap(true, Ordering::SeqCst) {
                    std::process::exit(0);
                }
                log::info!("[App] Received Ctrl+C, shutting down...");
                shutdown_processes(&app_handle_for_ctrlc);
                std::process::exit(0);
            }) {
                log::warn!("[App] Failed to set Ctrl+C handler: {}", e);
            }

            #[cfg(desktop)]
            app.handle()
                .plugin(tauri_plugin_updater::Builder::new().build())?;

            if minimize_on_startup {
                // On Linux, let the frontend handle minimize after tray menu setup.
                #[cfg(target_os = "linux")]
                app.state::<AppState>()
                    .initial_minimize_pending
                    .store(true, Ordering::Relaxed);
                #[cfg(not(target_os = "linux"))]
                hide_main_window(app.handle());
            }

            spawn_deferred_init(app, startup_settings.onboarding_completed);

            Ok(())
        })
        .on_window_event(|_window, _event| {
            // On Linux, let the window destroy itself normally.
            // The app stays alive via RunEvent::ExitRequested + prevent_exit().
            #[cfg(not(target_os = "linux"))]
            if let tauri::WindowEvent::CloseRequested { api, .. } = _event {
                #[cfg(windows)]
                if is_windows_session_ending() {
                    log::info!("[App] Windows session ending, allowing window close");
                    return;
                }
                api.prevent_close();
                hide_main_window(_window.app_handle());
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
            projects::check_project_name_available,
            // GitHub commands
            github::save_github_token,
            github::get_github_token,
            github::has_github_token,
            github::delete_github_token,
            // Integration commands
            integrations::add_integration,
            integrations::update_integration,
            integrations::delete_integration,
            integrations::list_integrations,
            integrations::validate_integration_credentials,
            // Server commands
            servers::commands::list_servers,
            servers::commands::add_custom_server,
            servers::commands::add_provider_server,
            servers::commands::delete_server,
            servers::commands::list_server_regions,
            servers::commands::list_server_sizes,
            servers::commands::get_servers_for_integration,
            // IDE commands
            ide::detect_installed_ides,
            ide::open_in_ide,
            // Settings commands
            settings::get_settings,
            settings::update_settings,
            // Identity commands (age keys)
            identity::generate_age_key,
            identity::import_from_mnemonic,
            identity::has_age_key,
            identity::get_age_public_key,
            // Blob commands
            blob::create_user_blob,
            blob::get_user_blob,
            blob::update_user_blob,
            blob::has_user_blob,
            blob::import_user_blob_from_file,
            blob::pick_blob_file,
            blob::export_user_blob,
            // Team commands
            teams::create_team,
            teams::list_teams,
            teams::get_team,
            teams::update_team,
            teams::delete_team,
            teams::resolve_current_team,
            teams::select_team,
            // Team member commands
            teams::remove_member,
            teams::update_member_role,
            teams::update_member,
            // Team invitation ceremony
            teams::create_invitation,
            teams::confirm_invitation,
            teams::cancel_invitation,
            teams::join_team,
            // Team sync
            teams::get_sync_node_id,
            teams::get_team_sync_status,
            consume_initial_minimize,
            post_onboarding_init,
        ])
        .build({
            #[allow(unused_mut)]
            let mut context = tauri::generate_context!();
            #[cfg(debug_assertions)]
            {
                let config = context.config_mut();
                config.identifier = "app.spin.app.dev".into();
                config.product_name = Some("Spin App Dev".into());
                config.main_binary_name = Some("spin-app-dev".into());
            }
            context
        })
        .expect("error building tauri application")
        .run(|app_handle, event| {
            match &event {
                tauri::RunEvent::ExitRequested { api, code, .. } => {
                    if code.is_none() {
                        api.prevent_exit();
                        // On Linux, prevent_exit() keeps the app alive (tray behavior).
                        // On other platforms, dismiss the window and shut down.
                        #[cfg(not(target_os = "linux"))]
                        initiate_quit(app_handle);
                    }
                }
                tauri::RunEvent::Exit => {
                    if !SHUTTING_DOWN.swap(true, Ordering::SeqCst) {
                        log::info!("[App] Shutting down...");
                        shutdown_processes(app_handle);
                    }
                    log::info!("[App] Shutdown complete");
                }
                _ => {}
            }
        });
}
