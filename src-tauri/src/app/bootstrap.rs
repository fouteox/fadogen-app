use log::info;
use sqlx::SqlitePool;
use tauri::Manager;

use crate::commands;
use crate::domain::services::core::bundled::ensure_bundled_extracted;
use crate::domain::services::{cloudflared, composer, mailpit, php, vp};
use crate::domain::{projects, settings, shell, teams};
use crate::infra::bundled;
use crate::shared::constants::events;
use crate::shared::events as typed_events;
use crate::state::AppState;
use crate::{infra, tauri_emitter};

macro_rules! try_all {
    ($($result:expr),+ $(,)?) => { $($result?;)+ };
}

async fn detect_and_extract_bundled(pool: &SqlitePool) -> crate::error::Result<()> {
    let last_extracted_version = settings::repository::get_extracted_app_version(pool)
        .await
        .unwrap_or_default();
    let current_version = env!("CARGO_PKG_VERSION");
    let force = last_extracted_version != current_version;

    if force {
        if last_extracted_version.is_empty() {
            info!("[App] First launch of v{}", current_version);
        } else {
            info!(
                "[App] App updated ({} -> {}), comparing the bundled binaries and replacing cacert.pem",
                last_extracted_version, current_version
            );
        }
    }

    let bundled_php = bundled::detect_bundled_php()?;

    info!("[App] Detected bundled version: PHP {}", bundled_php);

    let bundled_php = php::BundledPhp {
        version: bundled_php,
    };

    // Caddy, cloudflared, the shim and Mailpit are compared with their
    // resource as `Refresh::for_launch` decides. Composer, which the app can
    // update, is installed when the bundled phar is newer than the installed
    // one. cacert.pem, which the app extends with its own authority, is
    // replaced only when the app version changes.
    let refresh = bundled::Refresh::for_launch(force);
    let (php_r, caddy_r, cf_r, shim_r, mp_r, comp_r) = tokio::join!(
        ensure_bundled_extracted(&bundled_php, pool),
        crate::domain::services::caddy::ensure_caddy_extracted(refresh),
        cloudflared::ensure_cloudflared_extracted(refresh),
        shell::ensure_fadogen_shim_extracted(refresh),
        mailpit::ensure_mailpit_extracted(refresh),
        composer::ensure_bundled_composer_extracted(pool),
    );
    try_all!(php_r, caddy_r, cf_r, shim_r, mp_r, comp_r);

    php::cacert::ensure_cacert(force)?;

    if force {
        settings::repository::set_extracted_app_version(pool, current_version).await?;
    }

    Ok(())
}

pub fn spawn_deferred_init(app: &tauri::App, onboarding_completed: bool) {
    let state = app.state::<AppState>();
    let pool = state.db.clone();
    let emitter = state.emitter.clone();
    let project_service = state.projects.service.clone();

    // Task 1: Heavy init, extract binaries, setup shell, cleanup, start services
    {
        let emitter = emitter.clone();
        let app_handle = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            // Phase 1: Parallel orphan cleanup + binary extraction
            let (orphan_result, bundled_result) = tokio::join!(
                tokio::task::spawn_blocking(|| {
                    crate::pid::cleanup_orphan_processes(
                        crate::domain::services::core::expected_exe_pattern,
                    )
                }),
                detect_and_extract_bundled(&pool),
            );
            // Settled either way: a failed extraction leaves the binaries as
            // they are, and the PKI status reads those.
            app_handle
                .state::<AppState>()
                .bundled_settled
                .send_replace(true);

            if let Err(e) = bundled_result {
                log::error!("[App] Fatal: failed to extract bundled binaries: {}", e);
                emitter.emit_serialized(
                    events::APP_FATAL_ERROR,
                    &typed_events::AppFatalError {
                        message: format!("Failed to extract bundled binaries: {}", e),
                    },
                );
                // No shell setup follows: its readers stop waiting on nothing.
                app_handle
                    .state::<AppState>()
                    .shell_warnings
                    .send_replace(Some(Vec::new()));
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
            let shell_warnings = shell::setup_on_startup().unwrap_or_else(|e| {
                log::warn!("[App] Shell integration setup failed: {}", e);
                Vec::new()
            });
            app_handle
                .state::<AppState>()
                .shell_warnings
                .send_replace(Some(shell_warnings));

            // Phase 2b: Ensure vp shims are set up (non-blocking)
            if let Err(e) = vp::service::ensure_shims().await {
                log::debug!("[App] vp shims not available (vp not installed?): {}", e);
            }
            let state = app_handle.state::<AppState>();
            state.vp.ensure_watcher(state.emitter.clone()).await;

            let (cleaned_dirs, cleaned_projects) = tokio::join!(
                project_service.cleanup_missing_watched_directories(),
                project_service.cleanup_missing_projects(),
            );
            let (cleaned_dirs, mut removed) = cleaned_dirs.unwrap_or_else(|e| {
                log::warn!("[App] Failed to clean watched directories: {}", e);
                (0, Vec::new())
            });
            let cleaned_projects = cleaned_projects.unwrap_or_else(|e| {
                log::warn!("[App] Failed to clean missing projects: {}", e);
                Vec::new()
            });
            if cleaned_dirs > 0 || !cleaned_projects.is_empty() {
                log::info!(
                    "[App] Cleanup: {} watched directories, {} projects removed",
                    cleaned_dirs,
                    cleaned_projects.len()
                );
            }
            // A native Octane server an app killed without its shutdown left
            // for a project now removed still holds its pair: the rows going
            // now are the last record of those ports (ADR 0028).
            removed.extend(cleaned_projects);
            {
                let state = app_handle.state::<AppState>();
                let _mode_guard = state.mode_switch_lock.lock().await;
                for project in removed.iter().filter(|p| p.octane_port.is_some()) {
                    commands::services::native_octane::stop_native_octane(&state, project).await;
                }
            }
            // The shim's index converges on the rows, whatever a previous
            // run left behind it.
            project_service.rewrite_project_index().await;

            // Phase 3: Auto-start services (only if onboarding is complete)
            if onboarding_completed {
                let state = app_handle.state::<AppState>();
                commands::lifecycle::auto_start_services(&state).await;
                emitter.emit_serialized(events::SERVICES_READY, &typed_events::ServicesReady);
            } else {
                log::info!("[App] Onboarding not completed, skipping service auto-start");
            }
        });
    }

    // Task 2: Restore directory watchers (independent, only if onboarding is complete)
    if onboarding_completed {
        let directory_watchers = state.projects.directory_watchers.clone();
        let wiring = crate::commands::projects::watcher_wiring(&state);
        tauri::async_runtime::spawn(async move {
            projects::restore_watchers_on_startup(wiring, directory_watchers).await;
        });
    }

    // Task 3: Fetch metadata (independent)
    {
        let app_handle = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            let state = app_handle.state::<AppState>();
            commands::fetch_all_metadata(&state).await;
        });
    }

    // Task 4: P2P sync startup (independent, only if onboarding is complete)
    if onboarding_completed {
        let sync_state = state.sync.clone();
        let pool = state.db.clone();
        let emitter = emitter.clone();
        tauri::async_runtime::spawn(async move {
            teams::sync::initialize_sync(emitter, pool, sync_state).await;
        });
    }

    // Task 5: Resume pending SSH-key rotations left unfinished by a previous run
    // (this device crashed mid-rotation, or it is the first admin online after the
    // one that started it). Admin teams only; a no-op without an identity.
    if onboarding_completed {
        let app_handle = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            commands::provisioning::resume_pending_rotations(app_handle).await;
        });
    }

    // Task 6: drive pending SSH-key rotations on every team blob change, so a
    // server that becomes exposed via a sync MERGE (on a device that didn't
    // perform the removal) is rotated without waiting for a restart. Idempotent +
    // single-flighted, so the blob updates a rotation itself emits don't loop.
    if onboarding_completed {
        use tauri::Listener;
        let app_handle = app.handle().clone();
        app.handle()
            .listen(events::TEAM_BLOB_UPDATED, move |event| {
                let Ok(payload) = serde_json::from_str::<serde_json::Value>(event.payload()) else {
                    return;
                };
                let Some(team_id) = payload.get("teamId").and_then(|v| v.as_str()) else {
                    return;
                };
                let app_handle = app_handle.clone();
                let team_id = team_id.to_string();
                tauri::async_runtime::spawn(commands::provisioning::resume_team_rotations(
                    app_handle, team_id,
                ));
            });
    }
}

pub fn setup(app: &mut tauri::App) -> std::result::Result<(), Box<dyn std::error::Error>> {
    use crate::paths;

    #[cfg(all(target_os = "linux", feature = "webdriver"))]
    {
        use gtk::glib::prelude::ObjectExt;
        use gtk::glib::subclass::SignalId;
        use gtk::prelude::WidgetExt;
        use tauri::Listener;

        let handle = app.handle().clone();
        app.listen("probe:port", move |event| {
            let Ok(mode) = serde_json::from_str::<String>(event.payload()) else {
                return;
            };
            let app = handle.clone();
            let _ = handle.run_on_main_thread(move || {
                let Some(window) = app.get_webview_window("main") else {
                    return;
                };
                let Ok(native) = window.gtk_window() else {
                    return;
                };
                let Some(accessible) = native.accessible() else {
                    return;
                };
                let message = "Enter a whole number in the indicated range.";
                let signal = if mode == "announcement" {
                    "announcement"
                } else {
                    "notification"
                };
                let Some(id) = SignalId::lookup(signal, accessible.type_()) else {
                    let _ = window.eval("document.body.dataset.signal='unsupported';");
                    return;
                };
                if signal == "announcement" {
                    accessible.emit::<()>(id, &[&message]);
                } else {
                    let level = if mode == "polite" {
                        gtk::atk::ffi::ATK_LIVE_POLITE
                    } else {
                        gtk::atk::ffi::ATK_LIVE_ASSERTIVE
                    };
                    accessible.emit::<()>(id, &[&message, &level]);
                }
                let _ = window.eval("document.body.dataset.signal='sent';");
            });
        });
    }

    paths::init_app_handle(app.handle())
        .map_err(|error| format!("Failed to initialize app handle: {error}"))?;
    paths::init_app_data_dir(app.handle())
        .map_err(|error| format!("Failed to initialize app data directory: {error}"))?;
    paths::init_resource_dir(app.handle())
        .map_err(|error| format!("Failed to initialize resource directory: {error}"))?;

    // A concurrent startup must never clean up another process's pending restore.
    app.manage(infra::files::ProfileLock::acquire(paths::app_data_dir()?)?);

    // Install the OS credential store as keyring-core's default before any
    // command can read or write a secret. Failures surface here (e.g., DBus
    // unavailable on a headless Linux setup) instead of being deferred to
    // the first credential access.
    infra::keychain::init()
        .map_err(|error| format!("Failed to initialize OS credential store: {error}"))?;

    log::info!(
        "[App] Data directory: {}",
        paths::app_data_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|e| format!("ERROR: {}", e))
    );
    log::info!(
        "[App] Resource directory: {}",
        paths::resolve_resource("resources")
            .map(|p| p.display().to_string())
            .unwrap_or_else(|e| format!("ERROR: {}", e))
    );

    let pool = tauri::async_runtime::block_on(infra::db::init())
        .map_err(|error| format!("Failed to initialize database: {error}"))?;

    tauri::async_runtime::block_on(crate::domain::blob::recovery::resume(&pool))?;
    let startup_settings =
        tauri::async_runtime::block_on(settings::repository::get_settings(&pool))?;
    let minimize_on_startup = startup_settings.minimize_on_startup;

    let emitter = tauri_emitter(app.handle());
    app.manage(AppState::new(pool, emitter));

    super::tray::build_tray_icon(app)?;
    super::lifecycle::setup_ctrlc_handler(app.handle());

    #[cfg(desktop)]
    app.handle()
        .plugin(tauri_plugin_updater::Builder::new().build())?;

    if minimize_on_startup {
        #[cfg(not(target_os = "linux"))]
        super::window::hide_main_window(app.handle());

        app.state::<AppState>()
            .initial_minimize_pending
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    tauri::async_runtime::spawn(super::project_feedback::watch(app.handle().clone()));
    spawn_deferred_init(app, startup_settings.onboarding_completed);

    Ok(())
}
