mod bootstrap;
mod events;
pub(crate) mod lifecycle;
mod logging;
mod project_feedback;
mod tray;
pub(crate) mod window;

#[cfg(not(target_os = "linux"))]
use lifecycle::initiate_quit;
use lifecycle::{SHUTTING_DOWN, shutdown_processes};
use std::sync::atomic::Ordering;
#[cfg(not(target_os = "linux"))]
use tauri::Manager;

// The embedded WebDriver server answers anyone who reaches its loopback port,
// so the feature that compiles it stops a release build here.
#[cfg(all(feature = "webdriver", not(debug_assertions)))]
compile_error!("the `webdriver` feature serves the end-to-end suite and builds in debug only");

/// Builds the `tauri_specta::Builder` populated with every command and event
/// exported to the frontend.
///
/// Extracted from [`run`] so tests can drive the TypeScript export without
/// spinning up a Tauri runtime, running the export end-to-end is the only
/// way to catch self-referential type definitions inside the bindings
/// generator, which otherwise stack-overflow only at app startup.
pub(crate) fn build_specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    use crate::shared::events as ev;

    tauri_specta::Builder::<tauri::Wry>::new()
        // A command that fails resolves to `{ status: "error", error }`, the
        // shape the frontend reads, where the default rejects the promise.
        .error_handling(tauri_specta::ErrorHandlingMode::Result)
        // Adds `mockCommands`, which the frontend tests stub the backend with. The
        // app never calls it, so the bundler leaves it out of the build.
        .mocks()
        .commands(tauri_specta::collect_commands![
            // App commands
            crate::commands::app::consume_initial_minimize,
            crate::commands::app::post_onboarding_init,
            // PHP commands
            crate::commands::services::php::list_php_versions,
            crate::commands::services::php::get_default_php_version,
            crate::commands::services::php::set_default_php_version,
            crate::commands::services::php::start_php_fpm,
            crate::commands::services::php::stop_php_fpm,
            crate::commands::services::php::stop_all_php_fpm,
            crate::commands::services::php::get_php_fpm_status,
            crate::commands::services::php::download_php_version,
            crate::commands::services::php::update_php_version,
            crate::commands::services::php::remove_php_version,
            crate::commands::services::php::get_available_php_versions,
            crate::commands::services::php::get_php_config,
            crate::commands::services::php::update_php_config,
            crate::commands::services::php::open_php_config_dir,
            // Caddy commands
            crate::commands::services::caddy::start_caddy,
            crate::commands::services::caddy::stop_caddy,
            crate::commands::services::caddy::reload_caddy,
            crate::commands::services::caddy::get_caddy_status,
            crate::commands::services::caddy::get_caddy_logs,
            crate::commands::services::caddy::reconcile_project,
            crate::commands::services::caddy::reconcile_all_projects,
            crate::commands::services::caddy::get_pki_status,
            crate::commands::services::caddy::setup_pki,
            // Mode commands
            crate::commands::services::mode::get_mode_status,
            crate::commands::services::mode::plan_native_switch,
            crate::commands::services::mode::get_native_builds,
            crate::commands::services::mode::set_project_mode,
            crate::commands::services::mode::reconcile_containers,
            crate::commands::services::mode::get_unit_logs,
            crate::commands::services::mode::get_project_container_state,
            crate::commands::services::mode::set_project_container_state,
            crate::commands::services::mode::copy_project_data_into_pod,
            crate::commands::services::mode::keep_project_pod_data,
            // Mailpit commands
            crate::commands::services::mailpit::get_mailpit_status,
            crate::commands::services::mailpit::get_mailpit_logs,
            crate::commands::services::mailpit::clear_mailpit_logs,
            // Reverb commands
            crate::commands::services::reverb::get_reverb_status,
            crate::commands::services::reverb::install_reverb,
            crate::commands::services::reverb::remove_reverb,
            crate::commands::services::reverb::start_reverb,
            crate::commands::services::reverb::stop_reverb,
            crate::commands::services::reverb::update_reverb_config,
            crate::commands::services::reverb::get_reverb_logs,
            crate::commands::services::reverb::clear_reverb_logs,
            crate::commands::services::reverb::check_reverb_update,
            crate::commands::services::reverb::update_reverb,
            crate::commands::services::reverb::refresh_reverb_metadata,
            // Garage commands
            crate::commands::services::garage::get_garage_status,
            crate::commands::services::garage::install_garage,
            crate::commands::services::garage::remove_garage,
            crate::commands::services::garage::start_garage,
            crate::commands::services::garage::stop_garage,
            crate::commands::services::garage::update_garage_config,
            crate::commands::services::garage::get_garage_logs,
            crate::commands::services::garage::clear_garage_logs,
            crate::commands::services::garage::check_garage_update,
            crate::commands::services::garage::update_garage,
            crate::commands::services::garage::refresh_garage_metadata,
            crate::commands::services::garage::get_garage_credentials,
            crate::commands::services::garage::create_garage_bucket,
            // Typesense commands
            crate::commands::services::typesense::get_typesense_status,
            crate::commands::services::typesense::install_typesense,
            crate::commands::services::typesense::remove_typesense,
            crate::commands::services::typesense::start_typesense,
            crate::commands::services::typesense::stop_typesense,
            crate::commands::services::typesense::update_typesense_config,
            crate::commands::services::typesense::get_typesense_logs,
            crate::commands::services::typesense::clear_typesense_logs,
            crate::commands::services::typesense::check_typesense_update,
            crate::commands::services::typesense::update_typesense,
            crate::commands::services::typesense::refresh_typesense_metadata,
            crate::commands::services::typesense::get_typesense_credentials,
            // Composer commands
            crate::commands::services::composer::get_composer_info,
            crate::commands::services::composer::update_composer,
            // Vite+ (vp) commands
            crate::commands::services::vp::install_vp,
            crate::commands::services::vp::upgrade_vp,
            crate::commands::services::vp::remove_vp,
            crate::commands::services::vp::get_vp_status,
            crate::commands::services::vp::check_vp_update,
            crate::commands::services::vp::vp_env_list,
            crate::commands::services::vp::vp_env_list_remote,
            crate::commands::services::vp::vp_env_install,
            crate::commands::services::vp::vp_env_uninstall,
            crate::commands::services::vp::vp_env_update,
            crate::commands::services::vp::vp_env_default,
            crate::commands::services::vp::vp_env_unset_default,
            crate::commands::services::vp::vp_env_pin,
            // Datastore commands
            crate::commands::services::datastore::list_services,
            crate::commands::services::datastore::list_databases,
            crate::commands::services::datastore::list_caches,
            crate::commands::services::datastore::get_available_services,
            crate::commands::services::datastore::refresh_services_metadata,
            crate::commands::services::datastore::install_service,
            crate::commands::services::datastore::update_service,
            crate::commands::services::datastore::remove_service,
            crate::commands::services::datastore::start_service,
            crate::commands::services::datastore::stop_service,
            crate::commands::services::datastore::update_service_config,
            crate::commands::services::datastore::validate_service_port,
            crate::commands::services::datastore::suggest_service_port,
            crate::commands::services::datastore::get_service_logs,
            crate::commands::services::datastore::clear_service_logs,
            crate::commands::services::datastore::get_datastore_startup_errors,
            crate::commands::services::datastore::clear_datastore_startup_error,
            crate::commands::services::datastore::get_service_credentials,
            // Cloudflared tunnel commands
            crate::commands::services::cloudflared::start_quick_tunnel,
            crate::commands::services::cloudflared::local_vite_assets,
            crate::commands::services::cloudflared::stop_quick_tunnel,
            crate::commands::services::cloudflared::get_tunnel_status,
            crate::commands::services::cloudflared::get_all_tunnel_statuses,
            crate::commands::services::cloudflared::set_sharing_password,
            // Project commands
            crate::commands::projects::pick_and_watch_directory,
            crate::commands::projects::list_watched_directories,
            crate::commands::projects::remove_watched_directory,
            crate::commands::projects::list_projects,
            crate::commands::projects::get_project,
            crate::commands::projects::update_project,
            crate::commands::projects::detect_project_server,
            crate::commands::projects::get_compiler,
            crate::commands::projects::prepare_project_rust,
            crate::commands::projects::prepare_project_go,
            crate::commands::project_processes::project_activity,
            crate::commands::project_processes::project_processes,
            crate::commands::project_processes::project_proxy_notice,
            crate::commands::project_processes::manual_processes,
            crate::commands::project_processes::save_project_process,
            crate::commands::project_processes::remove_project_process,
            crate::commands::project_processes::start_project_processes,
            crate::commands::project_processes::stop_project_processes,
            crate::commands::projects::prepare_laravel_cli,
            crate::commands::projects::set_project_octane,
            crate::commands::services::native_octane::get_native_octane_state,
            crate::commands::services::native_octane::restart_native_octane_server,
            crate::commands::projects::acknowledge_project_mode_notice,
            crate::commands::projects::delete_project,
            crate::commands::projects::check_project_name_available,
            crate::commands::projects::create_laravel_cli_project,
            crate::commands::projects::create_laravel_project,
            crate::commands::projects::create_symfony_project,
            // GitHub commands
            crate::commands::github::save_github_token,
            crate::commands::github::get_github_token,
            crate::commands::github::has_github_token,
            crate::commands::github::delete_github_token,
            // Integration commands
            crate::commands::integrations::get_providers,
            crate::commands::integrations::add_integration,
            crate::commands::integrations::update_integration,
            crate::commands::integrations::delete_integration,
            crate::commands::integrations::list_integrations,
            crate::commands::integrations::validate_integration_credentials,
            crate::commands::integrations::get_provider_capabilities,
            crate::commands::integrations::list_vps_provider_types,
            // Server commands
            crate::commands::servers::list_ssh_agent_identities,
            crate::commands::servers::list_servers,
            crate::commands::deployment::prepare_production_proxy,
            crate::commands::deployment::link_http_site,
            crate::commands::deployment::deploy_http_site,
            crate::commands::deployment::rollback_http_site,
            crate::commands::deployment::list_http_sites,
            crate::commands::deployment::remove_http_site,
            crate::commands::deployment::generate_site_workflow,
            crate::commands::deployment::export_site_workflow,
            crate::commands::deployment::configure_site_deployment_key,
            crate::commands::deployment::generate_site_app_secret,
            crate::commands::deployment::get_site_app_secret_status,
            crate::commands::deployment::publish_site_app_secret,
            crate::commands::deployment::declare_site_secret_incident,
            crate::commands::servers::add_custom_server,
            crate::commands::servers::add_provider_server,
            crate::commands::servers::refresh_server_ip,
            crate::commands::servers::rename_server,
            crate::commands::servers::delete_server,
            crate::commands::servers::list_server_regions,
            crate::commands::servers::list_server_sizes,
            crate::commands::servers::get_servers_for_integration,
            crate::commands::servers::list_cloudflare_zones,
            // Provisioning commands
            crate::commands::provisioning::provision_server,
            crate::commands::provisioning::reprovision_server,
            crate::commands::provisioning::cancel_provisioning,
            crate::commands::provisioning::configure_server_dns_provider,
            crate::commands::provisioning::retry_server_rotation,
            // IDE commands
            crate::commands::ide::detect_installed_ides,
            crate::commands::ide::open_in_ide,
            // Settings commands
            crate::commands::settings::get_settings,
            crate::commands::settings::update_settings,
            // Shell integration commands
            crate::commands::shell::get_shell_warnings,
            crate::commands::shell::dismiss_uncovered_shell,
            // Identity commands
            crate::commands::identity::generate_age_key,
            crate::commands::identity::import_from_mnemonic,
            crate::commands::identity::has_age_key,
            crate::commands::identity::get_age_public_key,
            // Blob commands
            crate::commands::blob::create_user_blob,
            crate::commands::blob::get_user_blob,
            crate::commands::blob::update_user_blob,
            crate::commands::blob::has_user_blob,
            crate::commands::blob::import_user_blob_from_file,
            crate::commands::blob::pick_blob_file,
            crate::commands::blob::export_user_blob,
            // Team commands
            crate::commands::teams::create_team,
            crate::commands::teams::list_teams,
            crate::commands::teams::get_team,
            crate::commands::teams::update_team,
            crate::commands::teams::delete_team,
            crate::commands::teams::resolve_current_team,
            crate::commands::teams::select_team,
            crate::commands::teams::remove_member,
            crate::commands::teams::update_member_role,
            crate::commands::teams::update_member,
            crate::commands::teams::acknowledge_credential_rotation,
            crate::commands::teams::create_invitation,
            crate::commands::teams::confirm_invitation,
            crate::commands::teams::cancel_invitation,
            crate::commands::teams::join_team,
            crate::commands::teams::confirm_join,
            crate::commands::teams::get_sync_node_id,
            crate::commands::teams::get_team_sync_status,
        ])
        .events(tauri_specta::collect_events![
            ev::AppFatalError,
            ev::TeamBlobUpdated,
            ev::TeamPeerConnected,
            ev::TeamPeerDisconnected,
            ev::TeamEvicted,
            ev::InviteJoinRequest,
            ev::InviteVerificationCode,
            ev::InviteAbandoned,
            ev::InviteJoinRejected,
            ev::TunnelStateChanged,
            ev::ProjectCreated,
            ev::ProjectUpdated,
            ev::ProjectDeleted,
            ev::PersonalBlobUpdated,
            ev::MachineStateChanged,
            ev::ImagePullProgress,
            ev::ImagePullComplete,
            ev::DataCopyProgress,
            ev::DataCopyComplete,
            ev::ServicesReady,
            ev::MetadataLoaded,
            ev::VpEnvChanged,
            ev::SyncReady,
            ev::SyncConnectivity,
            ev::ServiceInstallPhase,
            ev::ServiceInstallComplete,
            ev::ServiceUpdateComplete,
            ev::ServiceStatusChanged,
            ev::ServiceDownloadProgress,
            ev::ProjectGenerationProgress,
            ev::ProjectGenerationLog,
            ev::ProjectGenerationState,
            ev::ProvisioningProgress,
            ev::ProvisioningLog,
        ])
        // Globally allow the BigInt-typed Rust primitives (u64, i64, usize,
        // isize, u128, i128) to be exported as JS `number`. None of our
        // exposed counters or sizes can plausibly exceed `Number.MAX_SAFE_INTEGER`
        // (2^53), memory_mb tops out at petabytes, timestamps at hundreds
        // of millions of years, blob versions at billions, so the
        // "dangerous" precision loss is irrelevant here. Lets us drop the
        // per-field `#[specta(type = u32)]` annotations we used as a
        // workaround before.
        .dangerously_cast_bigints_to_number()
        // Treat `f64` as TS `number` (instead of `number | null`). Our only
        // wire-exposed `f64` is `ProjectGenerationProgress.progress`, which
        // is a 0.0-100.0 percentage and never NaN/Infinity, so the
        // null-modelling for those edge cases is unnecessary noise on the
        // frontend side.
        .semantic_types(
            specta_typescript::semantic::Configuration::default().enable_lossless_floats(),
        )
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() -> std::result::Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    {
        let mut args = std::env::args_os().skip(1);
        if args.next().as_deref() == Some(std::ffi::OsStr::new(tray::macos::ARG)) {
            let show = args.next().ok_or("Missing Show label")?;
            let quit = args.next().ok_or("Missing Quit label")?;
            return tray::macos::run(show.to_string_lossy().into(), quit.to_string_lossy().into());
        }
    }
    let _ = fix_path_env::fix();
    let specta_builder = build_specta_builder();

    #[cfg(debug_assertions)]
    specta_builder
        .export(
            specta_typescript::Typescript::default(),
            "../src/bindings.ts",
        )
        .map_err(|error| format!("Failed to export TypeScript bindings: {error}"))?;

    let mut logger = tauri_plugin_log::Builder::new()
        .targets([tauri_plugin_log::Target::new(
            tauri_plugin_log::TargetKind::Stdout,
        )])
        .level(log::LevelFilter::Debug)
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
        .level_for("tauri_plugin_updater", log::LevelFilter::Warn)
        .level_for("hickory_proto", log::LevelFilter::Error)
        .level_for("hickory_resolver", log::LevelFilter::Error)
        .level_for("netlink_packet_route", log::LevelFilter::Error)
        .level_for("portmapper", log::LevelFilter::Error)
        .level_for("igd_next", log::LevelFilter::Error)
        .level_for("i18n_embed", log::LevelFilter::Error)
        .level_for("keyring", log::LevelFilter::Error);
    if cfg!(debug_assertions) {
        let requested = std::env::var("FADOGEN_IROH_LOG").ok();
        for (target, level) in logging::transport_levels(requested.as_deref()) {
            logger = logger.level_for(target, level);
        }
    }
    let builder = tauri::Builder::default();
    // The first plugin: a second launch ends here, before it opens a log or a
    // profile the running instance holds. It lets go of the name once the
    // services are stopped, right before the process ends or the updater
    // starts the new version.
    #[cfg(not(target_os = "macos"))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        lifecycle::launched_again(app);
    }));
    let builder = builder
        .plugin(logger.build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .plugin(tauri_plugin_http::init());

    // The WebDriver server the end-to-end suite drives the webview through.
    // It serves no command, so no capability grants it anything.
    #[cfg(feature = "webdriver")]
    let builder = builder.plugin(tauri_plugin_wdio_webdriver::init());

    builder
        .invoke_handler(specta_builder.invoke_handler())
        .setup(move |app| {
            if cfg!(debug_assertions) {
                logging::install();
            }
            specta_builder.mount_events(app)?;
            bootstrap::setup(app)
        })
        .on_window_event(|_window, _event| {
            #[cfg(not(target_os = "linux"))]
            if let tauri::WindowEvent::CloseRequested { api, .. } = _event {
                #[cfg(windows)]
                if lifecycle::is_windows_session_ending() {
                    log::info!("[App] Windows session ending, allowing window close");
                    return;
                }
                api.prevent_close();
                window::hide_main_window(_window.app_handle());
            }
        })
        .build({
            // Each block below takes the context by value and gives it back, so
            // that a release build for Windows or macOS, where neither applies,
            // holds no binding that is mutable for nothing.
            let context = tauri::generate_context!();
            #[cfg(debug_assertions)]
            let context = {
                let mut context = context;
                let config = context.config_mut();
                config.identifier = "app.fadogen.app.dev".into();
                config.product_name = Some("Fadogen Dev".into());
                config.main_binary_name = Some("fadogen-dev".into());
                context
            };
            #[cfg(target_os = "linux")]
            let context = {
                let mut context = context;
                let config = context.config_mut();
                if let Some(win) = config.app.windows.first_mut() {
                    win.visible = true;
                    win.title_bar_style = tauri::utils::TitleBarStyle::Visible;
                    win.hidden_title = false;
                }
                context
            };
            context
        })?
        .run(|app_handle, event| match &event {
            tauri::RunEvent::ExitRequested { api, code, .. } if code.is_none() => {
                api.prevent_exit();
                #[cfg(not(target_os = "linux"))]
                initiate_quit(app_handle);
            }
            tauri::RunEvent::Exit => {
                if !SHUTTING_DOWN.swap(true, Ordering::SeqCst) {
                    log::info!("[App] Shutting down...");
                    shutdown_processes(app_handle);
                }
                log::info!("[App] Shutdown complete");
            }
            // Opening the app that runs without a window, from the Finder or
            // Spotlight.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } => lifecycle::launched_again(app_handle),
            _ => {}
        });
    Ok(())
}
