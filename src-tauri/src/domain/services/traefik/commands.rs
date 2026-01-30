//! Tauri commands for Traefik management.

use crate::AppState;
use tauri::State;

/// Gets the buffered Traefik logs.
#[tauri::command]
pub fn get_traefik_logs(state: State<'_, AppState>) -> Vec<String> {
    state
        .traefik_logs
        .read()
        .map(|logs| logs.iter().cloned().collect())
        .unwrap_or_default()
}
