//! Tauri commands for mode management.

use tauri::State;

use crate::AppState;
use crate::domain::services::caddy;
use crate::domain::services::error::Result as ServiceResult;
use crate::domain::services::mode::Platform;
use crate::domain::services::mode::manager::{
    get_mode_status as get_status, stop_native_services_except_proxy, switch_to_container,
    switch_to_native,
};
use crate::domain::services::mode::model::{
    ModeStatus, ModeSwitchSteps, NativeStopHandles, UnitPaths,
};
use crate::domain::services::mode::projects::ProjectPod;
use crate::domain::services::mode::{probe, units};
use crate::domain::settings::DevMode;
use crate::error::Result;
use crate::infra::paths;

/// Gets the current mode status.
#[tauri::command]
#[specta::specta]
pub async fn get_mode_status(state: State<'_, AppState>) -> Result<ModeStatus> {
    // Unresolvable app paths degrade the Units panel, never the status: the
    // Engine, Machine and Caddy states do not depend on them.
    let unit_paths = app_unit_paths()
        .inspect_err(|e| log::warn!("[Mode] App unit paths unavailable: {e}"))
        .ok();
    let mut status = get_status(
        &state.podman,
        Platform::current(),
        unit_paths.as_ref(),
        &state.caddy.running,
        &state.db,
    )
    .await?;
    // Application-layer state the domain observer knows nothing about: the
    // deferred startup records its pre-pull failure here, the polled status
    // carries it to the dashboard. Only in Container mode: once the user
    // switched to Native no Container reconciliation is pending, and coming
    // back runs a fresh pre-pull that clears or replaces the error anyway.
    if status.current_mode == DevMode::Container {
        status.startup_reconciliation_error =
            state.startup_reconciliation_error.read().await.clone();
    }
    // The newest live pull batch, whichever path emits it: a frontend that
    // mounted after the first progress event catches up through the polled
    // status (batch identities come from a monotonic counter).
    status.image_pull_progress = state
        .image_pull_live
        .read()
        .last_key_value()
        .map(|(_, progress)| progress.clone());
    Ok(status)
}

/// Switches the development mode.
#[tauri::command]
#[specta::specta]
pub async fn switch_dev_mode(state: State<'_, AppState>, mode: DevMode) -> Result<()> {
    // Serialized with the deferred Container-mode startup: its pod
    // reconciliation must never interleave with a switch.
    let _mode_guard = state.mode_switch_lock.lock().await;
    let mut steps = AppModeSwitchSteps { state: &state };
    match mode {
        DevMode::Native => {
            switch_to_native(
                &state.podman,
                &app_unit_paths()?,
                &state.db,
                &state.emitter,
                &mut steps,
            )
            .await?;
        }
        DevMode::Container => {
            switch_to_container(
                &state.podman,
                Platform::current(),
                &app_unit_paths()?,
                &state.db,
                &state.emitter,
                &mut steps,
            )
            .await?;
        }
    }
    Ok(())
}

/// Journal of one Spin Unit service (e.g. `mailpit.service`), most recent
/// lines. The name is validated in the domain against the services derived
/// from the delivered Units.
#[tauri::command]
#[specta::specta]
pub async fn get_unit_logs(state: State<'_, AppState>, service: String) -> Result<Vec<String>> {
    let delivered = units::delivered_units(&app_unit_paths()?);
    Ok(units::unit_logs(&state.podman, &delivered, &service).await?)
}

/// The host-side Unit directories, resolved from the app paths.
pub fn app_unit_paths() -> Result<UnitPaths> {
    Ok(UnitPaths {
        mailpit_data_dir: paths::mailpit_data_dir()?,
        reference_dir: paths::units_reference_dir()?,
    })
}

/// The mode switch steps driven on the live application state.
struct AppModeSwitchSteps<'a> {
    state: &'a AppState,
}

impl ModeSwitchSteps for AppModeSwitchSteps<'_> {
    async fn stop_native_services(&mut self) {
        let state = self.state;
        let native = NativeStopHandles {
            php_fpm: state.php.running_fpm.clone(),
            datastore: state.datastore.running_services.clone(),
            mailpit: state.mailpit.running.clone(),
            reverb: state.reverb.running.clone(),
            garage: state.garage.running.clone(),
            typesense: state.typesense.running.clone(),
            tunnels: state.tunnels.clone(),
        };
        stop_native_services_except_proxy(&native).await;
    }

    async fn images_ready(&mut self) {
        // Every pinned image the switch runs is present: a startup pre-pull
        // failure still displayed would be stale — even when the switch
        // later surfaces a post-pull failure as an `Err`. The generation
        // bump also invalidates any startup pull still in flight: its
        // eventual failure is superseded by this success. Bumped and
        // cleared under the error lock as one operation: the startup task
        // rechecks the generation under the same lock before publishing,
        // so its obsolete failure can never slip in between.
        let mut error = self.state.startup_reconciliation_error.write().await;
        self.state
            .image_pull_generation
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *error = None;
    }

    async fn probe_project_write(&mut self, pod: &ProjectPod) -> ServiceResult<()> {
        probe::probe_project_write(&self.state.podman, &pod.path, &pod.image).await
    }

    async fn apply_local_proxy(&mut self, mode: DevMode) -> ServiceResult<()> {
        let state = self.state;
        caddy::ensure_local_proxy(mode, state.emitter.clone(), &state.db, &state.caddy).await
    }

    async fn start_native_services(&mut self) {
        crate::commands::lifecycle::start_native_services(self.state).await;
    }
}
