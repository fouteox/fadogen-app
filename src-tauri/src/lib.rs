mod caddy;
mod db;
mod error;
mod models;
mod paths;
mod php;
mod projects;

use caddy::RunningCaddy;
use php::RunningFpm;
use projects::WatcherHandle;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::RwLock;

/// Application state shared across commands.
pub struct AppState {
    pub db: SqlitePool,
    pub running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    pub running_caddy: Arc<RwLock<Option<RunningCaddy>>>,
    pub directory_watchers: Arc<RwLock<HashMap<String, WatcherHandle>>>,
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
                .build(),
        )
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_persisted_scope::init())
        .setup(|app| {
            // Initialize paths using Tauri's path resolver (respects sandbox)
            paths::init_app_data_dir(app.handle())
                .expect("Failed to initialize app data directory");

            log::info!(
                "[App] Data directory: {}",
                paths::app_data_dir().unwrap().display()
            );

            let pool = tauri::async_runtime::block_on(db::init())
                .expect("Failed to initialize database");

            let directory_watchers = Arc::new(RwLock::new(HashMap::new()));

            app.manage(AppState {
                db: pool.clone(),
                running_fpm: Arc::new(RwLock::new(HashMap::new())),
                running_caddy: Arc::new(RwLock::new(None)),
                directory_watchers: directory_watchers.clone(),
            });

            // Restore watchers for existing watched directories
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                projects::restore_watchers_on_startup(
                    &app_handle,
                    &pool,
                    directory_watchers,
                )
                .await;
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                let app = window.app_handle();
                let state = app.state::<AppState>();
                tauri::async_runtime::block_on(async {
                    php::stop_all_fpm_internal(state.running_fpm.clone()).await;
                    caddy::stop_caddy_internal(state.running_caddy.clone()).await;
                });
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
            // Caddy commands
            caddy::start_caddy,
            caddy::stop_caddy,
            caddy::reload_caddy,
            caddy::get_caddy_status,
            caddy::reconcile_project,
            caddy::reconcile_all_projects,
            // Project commands
            projects::pick_and_watch_directory,
            projects::list_watched_directories,
            projects::remove_watched_directory,
            projects::list_projects,
            projects::get_project,
            projects::update_project,
            projects::delete_project,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
