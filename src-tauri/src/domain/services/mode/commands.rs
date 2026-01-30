//! Tauri commands for mode management.

use tauri::State;

use crate::domain::settings::DevMode;
use crate::error::Result;
use crate::AppState;

use super::docker::{check_compose_available, check_docker_installed, check_docker_running};
use super::manager::{get_mode_status as get_status, switch_to_docker, switch_to_native};
use super::model::ModeStatus;

/// Gets the current mode status.
#[tauri::command]
pub async fn get_mode_status(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<ModeStatus> {
    get_status(&app, &state.db).await
}

/// Switches the development mode.
#[tauri::command]
pub async fn switch_dev_mode(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    mode: DevMode,
) -> Result<()> {
    match mode {
        DevMode::Native => switch_to_native(&app, &state.db).await,
        DevMode::Docker => switch_to_docker(&app, &state.db).await,
    }
}

/// Checks if Docker is available (installed, running, compose available).
#[tauri::command]
pub fn check_docker_available() -> DockerAvailability {
    DockerAvailability {
        installed: check_docker_installed(),
        running: check_docker_running(),
        compose: check_compose_available(),
    }
}

/// Docker availability status.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerAvailability {
    pub installed: bool,
    pub running: bool,
    pub compose: bool,
}
