//! Tauri commands for mode management.

use tauri::State;

use crate::AppState;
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
    Ok(get_status(
        &state.podman,
        &state.caddy.running,
        &state.traefik.running,
        &state.db,
    )
    .await?)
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
                &state.podman,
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
