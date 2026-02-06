//! Tauri commands for Traefik management.

use crate::AppState;
use tauri::State;

/// Gets the buffered Traefik logs.
#[tauri::command]
pub fn get_traefik_logs(state: State<'_, AppState>) -> Vec<String> {
    crate::domain::services::common::get_logs(&state.traefik_logs)
}
