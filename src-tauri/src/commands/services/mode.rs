//! Tauri commands for mode management.

use std::collections::HashMap;

use tauri::State;

use crate::AppState;
use crate::domain::projects::DevMode;
use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::services::caddy;
use crate::domain::services::core::ServiceId;
use crate::domain::services::core::port_check;
use crate::domain::services::core::versioned_runtime;
use crate::domain::services::datastore::model::ServicesMetadata;
use crate::domain::services::error::{Result as ServiceResult, ServiceError};
use crate::domain::services::mode::Platform;
use crate::domain::services::mode::machine::MachineState;
use crate::domain::services::mode::manager::{
    ModeHandles, ProjectSwitch, ProjectTarget, switch_project,
};
use crate::domain::services::mode::model::{ModeStatus, ProjectSwitchSteps, UnitPaths};
use crate::domain::services::mode::native_plan::{
    self, NativeBuilds, NativeSwitchPlan, PhpLine, SharedUse,
};
use crate::domain::services::mode::projects::{ProjectPod, ProjectPodState};
use crate::domain::services::mode::status::{get_mode_status as get_status, observable_units};
use crate::domain::services::mode::{data_copy, probe, projects, units};
use crate::domain::services::php;
use crate::domain::services::php::model::PhpVersionMeta;
use crate::error::Result;
use crate::infra::paths;
use crate::infra::podman::PodmanPort;

mod cleanup;
mod native;
mod switch;
mod watchers;
pub(crate) use cleanup::{deleted_project_cleanup, remove_orphan_units_if_machine_running};
pub(crate) use native::native_builds_or_served;
use native::{apply_native_plan, native_switch_plan, read_native_builds};
pub(crate) use switch::{propagate_shared_service_port, switch_project_target};
pub(crate) use watchers::{reconcile_all_octane_watchers, reconcile_octane_watcher_at};

async fn observe_mode(state: &AppState) -> ModeStatus {
    // Unresolvable app paths degrade the Units panel, never the status: the
    // Engine, Machine and Caddy states do not depend on them.
    let unit_paths = app_unit_paths()
        .inspect_err(|e| log::warn!("[Mode] App unit paths unavailable: {e}"))
        .ok();
    get_status(
        &state.podman,
        Platform::current(),
        unit_paths.as_ref(),
        &state.caddy.running,
        &state.db,
    )
    .await
}

/// Gets the current mode status.
#[tauri::command]
pub async fn get_mode_status(state: State<'_, AppState>) -> Result<ModeStatus> {
    let mut status = observe_mode(&state).await;
    // The drive transport is read again when the Machine is seen coming up,
    // which the repair its warning names does while the app runs.
    state
        .observe_machine_running(status.machine == Some(MachineState::Running))
        .await;
    // Application-layer state the domain observer knows nothing about: the
    // deferred startup records its pre-pull failure here, and the polled
    // status carries it to the dashboard. The "Reconcile the containers"
    // action is what clears it, by replaying the reconciliation that failed
    // (ADR 0025).
    status.startup_reconciliation_error = state
        .startup_reconciliation_error
        .read()
        .await
        .as_ref()
        .map(|e| e.value.clone());
    // The PHP mutation debt lives in its OWN slot so neither failure can
    // displace the other; the more durable one wins the displayed banner
    // (review of PR #63).
    if let Some(php_debt) = state.php_mutation_error.read().await.as_ref() {
        status.startup_reconciliation_error = Some(php_debt.clone());
    }
    // No global failure pending: a per-project failure still deserves the
    // banner, the smallest project id, deterministically, until its own
    // repair clears it (review of PR #63). Nothing is filtered by mode any
    // more: every pending failure belongs to ONE project, whose own page
    // carries the retry (ADR 0025).
    if status.startup_reconciliation_error.is_none() {
        let projects = state.project_reconciliation_errors.read().await;
        status.startup_reconciliation_error = projects
            .iter()
            .min_by(|a, b| a.0.cmp(b.0))
            .map(|(_, e)| e.value.clone());
    }
    // The host checks run where the Engine is made ready and at launch, and
    // leave their outcome in the state. A warning about pods only means
    // something while a project runs in one.
    if status.has_container_projects {
        status
            .host_warnings
            .extend(state.linger_warning.read().await.clone());
        status
            .host_warnings
            .extend(state.network_online_warning.read().await.clone());
        status
            .host_warnings
            .extend(state.user_mode_networking_warning.read().await.clone());
        status
            .host_warnings
            .extend(state.drive_transport_warning.read().await.clone());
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

/// Replays the launch reconciliation of the container workloads: the
/// Machine, the deposited Units and the pods of every Container-mode
/// project. It consumes the two durable Machine tokens when it settles
/// without a failure, it replaces the global switch, which was the only
/// gesture that cleared `inventory_unread` (ADR 0025).
#[tauri::command]
pub async fn reconcile_containers(state: State<'_, AppState>) -> Result<()> {
    match crate::commands::lifecycle::reconcile_container_workloads(
        &state,
        crate::commands::lifecycle::ReconcileDriver::Gesture,
    )
    .await
    {
        // The pass records its own failure in the reconciliation slot for
        // the banner; the caller gets it too, so the action can report it
        // where the user clicked.
        Some(failure) => Err(failure.into()),
        None => Ok(()),
    }
}

/// Journal of one Fadogen Unit service (e.g. `fadogen-network.service`, a
/// project pod's `fadogen-<slug>-pod.service` or one of its members'
/// `fadogen-<slug>-php.service`), most recent lines. The name is validated
/// in the domain against the observed services, the static catalog plus
/// every deposited project pod and its members: it ends up on a remote
/// shell command line, nothing user-supplied may reach it.
#[tauri::command]
pub async fn get_unit_logs(state: State<'_, AppState>, service: String) -> Result<Vec<String>> {
    let unit_paths = app_unit_paths()?;
    // Unreadable reference copies degrade to the static catalog, exactly
    // like the status observation: the static catalog's journal does not
    // depend on the project references, only a project's Units do (review
    // of PR #63).
    let channel = state.podman.channel();
    let allowed: Vec<String> = match observable_units(&unit_paths, channel) {
        Ok(observable) => observable
            .into_iter()
            .map(|observable| observable.service)
            .collect(),
        Err(e) => {
            log::warn!("[Mode] Deposited project Units unreadable, static log allowlist only: {e}");
            units::service_names(&units::delivered_units_on(channel))
        }
    };
    Ok(units::unit_logs(&state.podman, &allowed, &service).await?)
}

/// What the project's deposited pod file records: whether it is switched
/// on, which its `[Install]` section says (ADR 0017), and the identity the
/// copy is pinned to, which every Unit of this project carries in the
/// observation so the page can show its own pod and members.
///
/// `None` means THIS project never deposited a pod, no file, or a file
/// pinned to another project's identity, as after a failed orphan cleanup
/// when a new project reuses a deleted one's hostname. The distinction
/// travels to the UI: a ghost's running service must not be presented as
/// this project's pod (review of PR #63).
#[tauri::command]
pub async fn get_project_container_state(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Option<ProjectPodState>> {
    let mut recorded =
        projects::recorded_pod_state(&state.db, &project_id, &paths::units_reference_dir()?)
            .await?;
    if let Some(pod) = &mut recorded
        && pod.switched_on
    {
        let project = state.projects.service.get_project(&project_id).await?;
        pod.application_ready = projects::compiled_server_ready(&state.podman, &project).await?;
    }
    Ok(recorded)
}

/// What a project's return to the Native mode needs on this machine
/// (ADR 0025): the majors to install and where, the `.env` keys that move
/// with them, and what the project loses on a platform whose metadata
/// serves no binary for one of its services.
///
/// Read-only: this is the preview the developer validates. The switch
/// itself recomputes the plan and is the only thing that acts.
#[tauri::command]
pub async fn plan_native_switch(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<NativeSwitchPlan> {
    Ok(native_switch_plan(&state, &project_id).await?.1)
}

/// The native builds this platform serves for the services it may lack,
/// what a creation form says on the cards of the services a project could
/// not come back native with (ADR 0025). A form has no project to plan for,
/// so it reads the facts the plan itself warns from.
#[tauri::command]
pub async fn get_native_builds(state: State<'_, AppState>) -> Result<NativeBuilds> {
    let probes = SharedUse {
        typesense: true,
        garage: true,
    };
    Ok(read_native_builds(&state, probes).await?.1)
}

/// Switches one project between the three states of ADR 0025: Native,
/// Container switched off, Container switched on. Moving a project INTO the
/// Container mode switches its pod on, that is what the developer asked
/// for, and the interrupteur below is what turns it off again without
/// leaving the mode.
///
/// `plan_accepted` is the developer's validation of the plan the other
/// direction needs: a Native gesture whose plan has something to say is
/// refused without it, before anything moves. A plan that asks for nothing
/// never needs it.
#[tauri::command]
pub async fn set_project_mode(
    state: State<'_, AppState>,
    project_id: String,
    mode: DevMode,
    plan_accepted: bool,
) -> Result<()> {
    set_mode(&state, &project_id, mode, plan_accepted).await
}

async fn set_mode(
    state: &AppState,
    project_id: &str,
    mode: DevMode,
    plan_accepted: bool,
) -> Result<()> {
    match mode {
        DevMode::Native => {
            let switched = {
                // Held until the mode write: the line the plan installed or
                // checked stays installed, and stays the project's, for the
                // switch that follows.
                let _line = state.php.native_line_gate.read().await;
                // Before the switch, never during: an install or a write
                // that fails leaves a container project untouched, and the
                // developer retries.
                let _project = apply_native_plan(state, project_id, plan_accepted).await?;
                let switched =
                    switch::switch_entered_project(state, project_id, ProjectTarget::Native).await;
                settle_gesture(state, project_id, switched).await
            };
            if switched.is_ok() {
                crate::commands::services::native_octane::start_deferred_native_octane(
                    state, project_id,
                )
                .await;
            }
            switched
        }
        DevMode::Container => {
            apply_project_target(state, project_id, ProjectTarget::Container(true)).await
        }
    }
}

/// Switches one project's pod on or off without leaving the Container mode
/// (the interrupteur of ADR 0017): redeposit with or without the
/// `[Install]` section, then start or stop the pod's service. Serialized
/// with the other gestures; the pull of a missing image runs before the
/// lock, with progress events.
#[tauri::command]
pub async fn set_project_container_state(
    state: State<'_, AppState>,
    project_id: String,
    enabled: bool,
) -> Result<()> {
    apply_project_target(&state, &project_id, ProjectTarget::Container(enabled)).await
}

/// Copies into the project's pod the data its members are still owed,
/// replacing what they hold: a backup of it is kept. The gesture that
/// answers a copy that failed, or one the app held rather than replace what
/// the pod had written since.
#[tauri::command]
pub async fn copy_project_data_into_pod(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<()> {
    apply_project_target(&state, &project_id, ProjectTarget::ContainerWithItsData).await
}

/// The other answer: the pod keeps what it holds, and its members are owed
/// nothing any more.
#[tauri::command]
pub async fn keep_project_pod_data(state: State<'_, AppState>, project_id: String) -> Result<()> {
    keep_pod_data(&state, &project_id).await
}

async fn keep_pod_data(state: &AppState, project_id: &str) -> Result<()> {
    let _project = state.projects.gates.enter(project_id).await;
    let _mode_guard = state.mode_switch_lock.lock().await;
    // A project back in the Native mode is owed nothing.
    if state.projects.service.get_project(project_id).await?.mode != DevMode::Container {
        return Ok(());
    }
    let unit_paths = app_unit_paths()?;
    let pod = projects::resolve_project_pod(
        &state.db,
        &unit_paths.php_settings_root,
        &unit_paths.reference_dir,
        project_id,
        true,
        None,
        NativeBuilds::all_served(),
    )
    .await?;
    data_copy::keep_member_data(&state.podman, &pod, &unit_paths).await?;
    state.clear_project_reconciliation_error(project_id).await;
    Ok(())
}

/// One user-driven target, with the bookkeeping they all share.
async fn apply_project_target(
    state: &AppState,
    project_id: &str,
    target: ProjectTarget,
) -> Result<()> {
    let switched = switch_project_target(state, project_id, target).await;
    settle_gesture(state, project_id, switched).await
}

/// A success resolves the project's pending failure, a failure records it
/// under that project alone.
async fn settle_gesture(
    state: &AppState,
    project_id: &str,
    switched: Result<ProjectSwitch>,
) -> Result<()> {
    match switched {
        // NotDeposited and NotInContainerMode only exist for the internal
        // reconciliation; an explicit target always decides the mode.
        Ok(
            ProjectSwitch::Applied
            | ProjectSwitch::NotDeposited
            | ProjectSwitch::NotInContainerMode,
        ) => {
            // A successful gesture resolves THIS project's pending failure
            // and no other's: each project keeps its own recovery signal
            // (review of PR #63).
            state.clear_project_reconciliation_error(project_id).await;
            Ok(())
        }
        // Superseded: a NEWER gesture completed while this one had the
        // lock released, nothing is pending, the freshest state stands,
        // and recording it would strand a banner the newer gesture's own
        // success cleanup already made moot (review of PR #63).
        Err(failure @ crate::error::AppError::Service(ServiceError::GestureSuperseded)) => {
            Err(failure)
        }
        Err(failure) => {
            // A partial gesture can have flipped the recorded state before
            // failing (ON deposited, then the start or the proxy broke):
            // the settled switch renders checked with no same-state retry
            // action, so the failure is recorded under ITS project,
            // independently per project, and only a confirmed NotFound
            // (the deletion race) suppresses it (review of PR #63).
            state
                .record_project_reconciliation_error(project_id, &failure)
                .await;
            Err(failure)
        }
    }
}

/// The host-side Unit directories, resolved from the app paths.
pub fn app_unit_paths() -> Result<UnitPaths> {
    Ok(UnitPaths {
        reference_dir: paths::units_reference_dir()?,
        data_backup_dir: paths::data_backup_dir()?,
        php_settings_root: paths::php_settings_root()?,
    })
}

#[cfg(test)]
async fn print_observed_mode(state: &AppState) {
    let status = observe_mode(state).await;
    println!(
        "[bench] status has_container_projects={} has_machine={} machine={:?} podman={:?}",
        status.has_container_projects, status.has_machine, status.machine, status.podman
    );
    for unit in status.units.unwrap_or_default() {
        println!("[bench] unit {unit:?}");
    }
}

#[cfg(test)]
mod linux_bench_tests;

// Windows alone: the bench drives the WSL Machine of the runner.
#[cfg(all(test, windows))]
mod windows_bench_tests;

#[cfg(test)]
mod bench_setup;

#[cfg(test)]
mod tests;
