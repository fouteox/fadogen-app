//! Tauri commands for Traefik management.

use crate::AppState;
use tauri::State;

/// Gets the buffered Traefik logs.
#[tauri::command]
#[specta::specta]
pub fn get_traefik_logs(state: State<'_, AppState>) -> Vec<String> {
    crate::domain::services::singleton::get_logs(&state.traefik.logs)
}
