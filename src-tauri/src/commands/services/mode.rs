//! Tauri commands for mode management.

use tauri::State;

use crate::AppState;
use crate::domain::services::mode::docker::{
    check_compose_available, check_docker_installed, check_docker_running,
};
use crate::domain::services::mode::manager::{
    get_mode_status as get_status, switch_to_docker, switch_to_native,
};
use crate::domain::services::mode::model::{ModeStatus, NativeStopHandles};
use crate::domain::settings::DevMode;
use crate::error::Result;

/// Gets the current mode status.
#[tauri::command]
#[specta::specta]
pub async fn get_mode_status(state: State<'_, AppState>) -> Result<ModeStatus> {
    Ok(get_status(&state.caddy.running, &state.traefik.running, &state.db).await?)
}

/// Switches the development mode.
#[tauri::command]
#[specta::specta]
pub async fn switch_dev_mode(state: State<'_, AppState>, mode: DevMode) -> Result<()> {
    let emitter = &state.emitter;
    match mode {
        DevMode::Native => {
            switch_to_native(
                state.traefik.running.clone(),
                state.traefik.log_process.clone(),
                emitter,
                &state.db,
                crate::commands::lifecycle::start_native_services(&state),
            )
            .await?;
        }
        DevMode::Docker => {
            let native = NativeStopHandles {
                caddy: state.caddy.running.clone(),
                php_fpm: state.php.running_fpm.clone(),
                datastore: state.datastore.running_services.clone(),
                mailpit: state.mailpit.running.clone(),
                reverb: state.reverb.running.clone(),
                garage: state.garage.running.clone(),
                typesense: state.typesense.running.clone(),
            };
            switch_to_docker(
                &native,
                state.traefik.running.clone(),
                state.traefik.logs.clone(),
                state.traefik.log_process.clone(),
                emitter,
                &state.db,
            )
            .await?;
        }
    }
    Ok(())
}

/// Checks if Docker is available (installed, running, compose available).
#[tauri::command]
#[specta::specta]
pub async fn check_docker_available() -> DockerAvailability {
    DockerAvailability {
        installed: check_docker_installed().await,
        running: check_docker_running().await,
        compose: check_compose_available().await,
    }
}

/// Docker availability status.
#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DockerAvailability {
    pub installed: bool,
    pub running: bool,
    pub compose: bool,
}
