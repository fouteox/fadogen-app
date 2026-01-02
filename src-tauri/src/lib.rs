mod db;
mod error;
mod models;
mod paths;

use sqlx::SqlitePool;
use tauri::Manager;

/// Application state shared across commands.
pub struct AppState {
    pub db: SqlitePool,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            let pool = tauri::async_runtime::block_on(db::init())
                .expect("Failed to initialize database");

            app.manage(AppState { db: pool });

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
