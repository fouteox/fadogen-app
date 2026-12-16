//! Tauri commands for mode management.

use std::collections::HashMap;

use tauri::State;

use crate::AppState;
use crate::domain::projects::DevMode;
use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::services::caddy;
use crate::domain::services::core::ServiceId;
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
#[specta::specta]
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
#[specta::specta]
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
#[specta::specta]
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
#[specta::specta]
pub async fn get_project_container_state(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Option<ProjectPodState>> {
    Ok(
        projects::recorded_pod_state(&state.db, &project_id, &paths::units_reference_dir()?)
            .await?,
    )
}

/// What a project's return to the Native mode needs on this machine
/// (ADR 0025): the majors to install and where, the `.env` keys that move
/// with them, and what the project loses on a platform whose metadata
/// serves no binary for one of its services.
///
/// Read-only: this is the preview the developer validates. The switch
/// itself recomputes the plan and is the only thing that acts.
#[tauri::command]
#[specta::specta]
pub async fn plan_native_switch(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<NativeSwitchPlan> {
    Ok(native_switch_plan(&state, &project_id).await?.1)
}

/// Whether a shared service's metadata probe proves this platform serves no
/// binary for it. Only a 404 does: it is the answer of a file that was never
/// published for this platform and architecture. Every other failure leaves
/// the question open, and an open question is not a warning.
fn platform_serves<T>(probe: crate::domain::services::error::Result<T>) -> bool {
    match probe {
        Ok(_) => true,
        Err(crate::domain::services::error::ServiceError::Infra(
            crate::infra::error::InfraError::NotFound(_),
        )) => false,
        Err(e) => {
            log::warn!("[Mode] Shared service metadata unreadable, not reported as missing: {e}");
            true
        }
    }
}

/// How long a shared service's metadata probe may take. The download
/// client behind it allows minutes and retries, sized for archives: a host
/// that accepts the connection and stalls would hold a creation form or a
/// mode menu for as long.
const SHARED_PROBE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// [`platform_serves`] over a probe bounded by `deadline`. A probe dropped
/// at its deadline leaves the question open like any other failure.
async fn platform_serves_within<T>(
    deadline: std::time::Duration,
    probe: impl Future<Output = crate::domain::services::error::Result<T>>,
) -> bool {
    match tokio::time::timeout(deadline, probe).await {
        Ok(answer) => platform_serves(answer),
        Err(_) => {
            log::warn!("[Mode] Shared service metadata unanswered, not reported as missing");
            true
        }
    }
}

/// The one read of what this platform serves natively, behind both the plan
/// of a way back and the announcement of a creation form (ADR 0025). The
/// datastore metadata is the cached one, fetched once. A 404 is the only
/// answer that says this platform has no binary of a shared service: an
/// offline machine, a timeout or a 500 say nothing about the platform, and
/// must not fabricate a warning that would then demand a validation for a
/// plan nobody can trust.
async fn read_native_builds(
    state: &AppState,
    probes: SharedUse,
) -> Result<(ServicesMetadata, NativeBuilds)> {
    let metadata = state.datastore.service.require_metadata().await?;
    // Independent questions, asked together: the slower one is all a form
    // waits for.
    let (typesense, garage) = tokio::join!(
        async {
            !probes.typesense
                || platform_serves_within(
                    SHARED_PROBE_DEADLINE,
                    crate::domain::services::typesense::download::fetch_metadata(),
                )
                .await
        },
        async {
            !probes.garage
                || platform_serves_within(
                    SHARED_PROBE_DEADLINE,
                    crate::domain::services::garage::download::fetch_metadata(),
                )
                .await
        },
    );
    let builds = NativeBuilds::read(&metadata, typesense, garage);
    Ok((metadata, builds))
}

/// [`read_native_builds`] for whoever shapes a pod from it, a project
/// gesture or a Container-mode creation. The read fails as a whole when the
/// datastore metadata cannot be had: nothing was learnt of the platform
/// then, and an open question is not a missing build.
pub(crate) async fn native_builds_or_served(state: &AppState, asked: SharedUse) -> NativeBuilds {
    match read_native_builds(state, asked).await {
        Ok((_, builds)) => builds,
        Err(e) => {
            log::warn!("[Mode] Native builds unread, the pod takes no new member: {e}");
            NativeBuilds::all_served()
        }
    }
}

/// The native builds this platform serves for the services it may lack,
/// what a creation form says on the cards of the services a project could
/// not come back native with (ADR 0025). A form has no project to plan for,
/// so it reads the facts the plan itself warns from.
#[tauri::command]
#[specta::specta]
pub async fn get_native_builds(state: State<'_, AppState>) -> Result<NativeBuilds> {
    let probes = SharedUse {
        typesense: true,
        garage: true,
    };
    Ok(read_native_builds(&state, probes).await?.1)
}

/// Reads the plan's inputs and computes it. This runs on every mode menu,
/// and the versions a platform serves do not move between two clicks. Only
/// the shared services the project actually uses are probed.
async fn native_switch_plan(
    state: &AppState,
    project_id: &str,
) -> Result<(projects::ProjectNativeInputs, NativeSwitchPlan)> {
    let inputs =
        projects::native_plan_inputs(&state.db, &app_unit_paths()?.reference_dir, project_id)
            .await?;
    let probes = SharedUse {
        typesense: inputs.derived.shared.typesense,
        garage: inputs.derived.shared.s3_endpoint.is_some(),
    };
    let (metadata, builds) = read_native_builds(state, probes).await?;
    let php_metadata = php_metadata_for(state, &inputs.php_version).await?;
    let php = php_metadata
        .as_ref()
        .map_or(PhpLine::Installed, |metadata| {
            PhpLine::missing(&inputs.php_version, metadata)
        });
    let plan = native_plan::build_plan(&native_plan::NativePlanInputs {
        derived: &inputs.derived,
        installed: &inputs.installed,
        deposited_database: inputs.deposited_database.clone(),
        deposited_cache: inputs.deposited_cache.clone(),
        copy_due: inputs.copy_due,
        metadata: &metadata,
        typesense_available: builds.typesense,
        garage_available: builds.garage,
        php,
    });
    Ok((inputs, plan))
}

/// The PHP metadata the plan reads for a version no native build of is
/// installed, `None` for one that is: a project that needs nothing never
/// waits on it. The cache lives as long as the app, so a version it does not
/// list, perhaps published since, earns one fresh read before the plan
/// refuses the way back; an unreachable network keeps the cached answer. A
/// version listed past its end of life stays there, no read changes it.
async fn php_metadata_for(
    state: &AppState,
    version: &str,
) -> Result<Option<HashMap<String, PhpVersionMeta>>> {
    if PhpLine::is_installed(version, php::manager::is_version_installed) {
        return Ok(None);
    }
    let cached = versioned_runtime::require_metadata(&state.php.service).await?;
    if !matches!(PhpLine::missing(version, &cached), PhpLine::Unserved(_)) {
        return Ok(Some(cached));
    }
    match versioned_runtime::refresh_metadata(&state.php.service).await {
        Ok(fresh) => Ok(Some(fresh)),
        Err(e) => {
            log::warn!("[Mode] PHP metadata not refreshed, the cached one stands: {e}");
            Ok(Some(cached))
        }
    }
}

/// Everything the plan asks for, run before the switch itself: a refusal
/// here leaves the project exactly where it was, in its pod, with nothing
/// installed and nothing written (ADR 0025).
///
/// The plan is recomputed here rather than carried from the preview: this
/// is the only truth that acts, and what the developer validated is that
/// the machine may gain these services, an instance installed meanwhile
/// simply makes the plan smaller.
async fn apply_native_plan(state: &AppState, project_id: &str, accepted: bool) -> Result<()> {
    let (inputs, plan) = native_switch_plan(state, project_id).await?;
    plan.require_consent(accepted)?;
    // First: the project renders to the PHP-FPM of its version the moment
    // the switch completes, and the services below serve nothing without it.
    // A version another gesture installed since the plan was read is the
    // install done, not a failure.
    if let Some(version) = &plan.php_install {
        match state
            .php
            .service
            .download_version(&state.emitter, version)
            .await
        {
            Ok(()) | Err(ServiceError::AlreadyInstalled(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    // The FPM starts here, while the project still runs in its pod: one
    // that cannot start refuses the switch instead of leaving a Native
    // project nothing serves. The `default` sentinel follows the default
    // version, whose FPM runs for every launch.
    if inputs.php_version != VERSION_DEFAULT {
        php::start_fpm_internal(&inputs.php_version, state.php.running_fpm.clone()).await?;
    }
    // A project with Octane on comes back to its own server, which runs on
    // the FrankenPHP of its version (ADR 0028): installed here, outside the
    // mode lock the switch holds, and one that cannot be refuses the switch.
    if state.projects.service.get_project(project_id).await?.octane {
        crate::commands::services::native_octane::prepare_frankenphp(state, &inputs.php_version)
            .await?;
    }
    for install in &plan.installs {
        // Auto-start on: the project renders to this instance the moment
        // the switch completes, so it has to be running.
        state
            .datastore
            .service
            .install_service(
                &state.emitter,
                install.service_type,
                &install.major,
                install.port,
                true,
            )
            .await?;
    }
    // Last, and only once every install landed: a `.env` pointing at a port
    // nothing listens on is worse than one still pointing at the old one.
    native_plan::apply_env_writes(&inputs.project_path, &plan.env_writes).await?;
    copy_data_back(state, project_id).await
}

/// The project's data follows it out of its pod (ADR 0025). Last of the
/// plan, so a copy that fails refuses the switch while the project still
/// runs in its pod, its target reloaded from the backup and its pod as the
/// copy found it.
async fn copy_data_back(state: &AppState, project_id: &str) -> Result<()> {
    Ok(data_copy::copy_back_to_native(
        &state.podman,
        &state.db,
        &app_unit_paths()?,
        project_id,
        &state.emitter,
        Platform::current(),
    )
    .await?)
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
#[specta::specta]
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
                apply_native_plan(state, project_id, plan_accepted).await?;
                apply_project_target(state, project_id, ProjectTarget::Native).await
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
#[specta::specta]
pub async fn set_project_container_state(
    state: State<'_, AppState>,
    project_id: String,
    enabled: bool,
) -> Result<()> {
    apply_project_target(&state, &project_id, ProjectTarget::Container(enabled)).await
}

/// The bookkeeping every user-driven target shares: a success resolves the
/// project's pending failure, a failure records it under that project alone.
async fn apply_project_target(
    state: &AppState,
    project_id: &str,
    target: ProjectTarget,
) -> Result<()> {
    match switch_project_target(state, project_id, target).await {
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

/// Propagates a shared native service's port move to the Container-mode
/// projects: the pods whose PHP member pins an address resolved from that
/// service are redeposited and restarted, the only gesture that recreates a
/// container and so the only one that propagates a pinned variable
/// (issue #138). A service no pod follows costs nothing.
///
/// Best effort: a project whose gesture fails records its own banner, and
/// the next launch reconciles whatever is left, the reconciliation there
/// compares the same rendering.
pub(crate) async fn propagate_shared_service_port(state: &AppState, service: ServiceId) {
    let Some(follows) = projects::pods_following(service) else {
        return;
    };
    let unit_paths = match app_unit_paths() {
        Ok(paths) => paths,
        Err(e) => {
            log::error!("[Mode] Unit paths unavailable, pods not redeposited: {e}");
            return;
        }
    };
    // Only the already-deposited projects: a never-deposited one has no
    // desired state to reconcile, and a launch never births one either
    // (ADR 0017).
    let pods = match projects::resolve_project_pods(
        &state.db,
        &unit_paths.reference_dir,
        &unit_paths.php_settings_root,
    )
    .await
    {
        Ok(pods) => pods,
        Err(e) => {
            log::error!("[Mode] Pods not resolved after {service:?} moved its port: {e}");
            return;
        }
    };
    for pod in pods.pods.iter().filter(|pod| follows(pod)) {
        if let Err(e) =
            switch_project_target(state, &pod.project_id, ProjectTarget::ContainerRecorded).await
        {
            log::error!(
                "[Mode] Project {} not redeposited after {service:?} moved its port: {e}",
                pod.slug
            );
        }
    }
}

/// The per-project switch on a plain state reference, shared with the
/// creation flow: a project created through Fadogen in Container mode is
/// born switched on and deposits its Units at creation (ADR 0017).
pub(crate) async fn switch_project_target(
    state: &AppState,
    project_id: &str,
    target: ProjectTarget,
) -> Result<ProjectSwitch> {
    let mut steps = AppProjectSwitchSteps { state, project_id };
    let switched = switch_project(
        &ModeHandles {
            podman: &state.podman,
            unit_paths: &app_unit_paths()?,
            pool: &state.db,
            emitter: &state.emitter,
            mode_switch_lock: &state.mode_switch_lock,
            platform: Platform::current(),
        },
        project_id,
        target,
        &mut steps,
    )
    .await;
    // The Octane watcher follows the state the gesture settled, including
    // a partial failure that flipped the recorded state before breaking:
    // reconciled from the actual recorded state either way (ADR 0018).
    let watcher = reconcile_octane_watcher(state, project_id).await;
    // So does the terminal of the project: the shim runs its PHP in the pod
    // exactly while the recorded mode is Container.
    state.projects.service.rewrite_project_index().await;
    let switched = switched?;
    // The gesture itself settled, but a watcher that should run could not
    // start: surfaced like any post-deposit failure, so the caller records
    // a retryable error instead of promising save-triggered reloads with
    // no watcher running (review of PR #64).
    watcher?;
    Ok(switched)
}

/// Removes the deposited Units of every project no longer in the database,
/// when the Machine is running: driven by the deletion flows, a deleted
/// project's pod would otherwise keep running, hold its published port and
/// come back at every Machine boot. Serialized with the project gestures.
/// On a Machine that is not running nothing happens here: it holds no port,
/// and the next container reconciliation removes the orphans anyway.
pub(crate) async fn remove_orphan_units_if_machine_running(state: &AppState) -> Result<()> {
    remove_orphans_recording(
        &state.podman,
        &state.db,
        &state.mode_switch_lock,
        &state.startup_reconciliation_error,
        &state.project_reconciliation_errors,
    )
    .await
}

/// [`remove_orphans_serialized`] with the cleanup slot kept honest: the
/// deletion driving this sweep is already committed, so a retry of the
/// deleting command can never reach the sweep again, the failure lands in
/// the reconciliation slot (never displacing a pending startup failure),
/// and a later successful sweep, global by construction, clears any
/// Cleanup-owned one (review of PR #63).
async fn remove_orphans_recording(
    podman: &crate::infra::podman::PodmanCli,
    pool: &sqlx::SqlitePool,
    mode_switch_lock: &tokio::sync::Mutex<()>,
    slot: &tokio::sync::RwLock<Option<crate::state::ReconciliationError>>,
    project_errors: &tokio::sync::RwLock<
        std::collections::HashMap<String, crate::state::ProjectReconciliationError>,
    >,
) -> Result<()> {
    use crate::state::{ReconciliationError, ReconciliationErrorSource};
    match remove_orphans_serialized(podman, pool, mode_switch_lock).await {
        Ok(()) => {
            // A deleted project's pending gesture failure has no
            // project-level retry left: pruned with the rows, or the
            // banner would keep demanding a full Container retry for a
            // project that no longer exists (review of PR #63). An
            // unreadable listing skips the pruning, the next sweep
            // retries.
            match crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
                .get_all()
                .await
            {
                Ok(projects) => {
                    let living: std::collections::HashSet<&str> =
                        projects.iter().map(|p| p.id.as_str()).collect();
                    project_errors
                        .write()
                        .await
                        .retain(|id, _| living.contains(id.as_str()));
                }
                Err(e) => log::warn!("[Mode] Project errors not pruned: {e}"),
            }
            let mut slot = slot.write().await;
            if matches!(
                slot.as_ref(),
                Some(e) if e.source == ReconciliationErrorSource::Cleanup
            ) {
                *slot = None;
            }
            Ok(())
        }
        Err(failure) => {
            let mut slot = slot.write().await;
            // Only an empty or Cleanup-owned slot takes the sweep failure:
            // a pending startup rollout or an unrepaired PHP mutation is
            // not displaced by it (review of PR #63).
            if !matches!(
                slot.as_ref(),
                Some(e) if e.source != ReconciliationErrorSource::Cleanup
            ) {
                *slot = ReconciliationError::cleanup(&failure);
            }
            Err(failure)
        }
    }
}

/// Core of the deletion cleanup, on plain handles so the filesystem watcher
/// can run it too. The lock comes BEFORE the Machine is observed: a gesture
/// moving a project into the Container mode has resolved its pod but not
/// yet deposited it, and an unlocked early return would skip the cleanup
/// while that gesture then deposits the deleted project (review of PR #63).
/// Waiting behind a running gesture is the point: the deletion then runs
/// after it and removes anything it deposited.
///
/// The host state is what decides, not a mode: there is no global mode
/// left (ADR 0025), and a Machine that is not running holds no port and
/// hosts no pod, the next container reconciliation sweeps whatever
/// survives. A host without a Machine is always swept. An unobservable
/// Machine is swept anyway: the removal is idempotent, and skipping it would
/// leave a deleted project's pod running.
async fn remove_orphans_serialized(
    podman: &crate::infra::podman::PodmanCli,
    pool: &sqlx::SqlitePool,
    mode_switch_lock: &tokio::sync::Mutex<()>,
) -> Result<()> {
    use crate::domain::services::mode::machine;
    let _mode_guard = mode_switch_lock.lock().await;
    if matches!(machine::observe_host(podman).await, Ok(host) if !host.ready()) {
        return Ok(());
    }
    crate::domain::services::mode::projects::remove_orphan_project_units(
        podman,
        pool,
        &paths::units_reference_dir()?,
    )
    .await?;
    Ok(())
}

/// The cleanup closure the filesystem watcher runs after deleting a project
/// row: the same serialized orphan removal as the deletion commands, its
/// failures persisted in the startup error slot, this path has no caller
/// to surface them to (review of PR #63).
pub(crate) fn deleted_project_cleanup(
    state: &AppState,
) -> crate::domain::projects::watcher::DeletedProjectCleanup {
    let pool = state.db.clone();
    let mode_switch_lock = state.mode_switch_lock.clone();
    let startup_error = state.startup_reconciliation_error.clone();
    let project_errors = state.project_reconciliation_errors.clone();
    let octane_watchers = state.projects.octane_watchers.clone();
    let processes = state.projects.processes.clone();
    let native_octane = state.projects.native_octane.clone();
    std::sync::Arc::new(move || {
        let pool = pool.clone();
        let mode_switch_lock = mode_switch_lock.clone();
        let startup_error = startup_error.clone();
        let project_errors = project_errors.clone();
        let octane_watchers = octane_watchers.clone();
        let processes = processes.clone();
        let native_octane = native_octane.clone();
        Box::pin(async move {
            // A deleted project's Octane watcher dies with its row, or it
            // would keep firing execs at a pod being removed (ADR 0018). An
            // unreadable listing prunes nothing, the next gesture retries.
            match crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
                .get_all()
                .await
            {
                Ok(projects) => {
                    let living: std::collections::HashSet<String> =
                        projects.into_iter().map(|p| p.id).collect();
                    processes.retain_projects(&living);
                    octane_watchers
                        .write()
                        .await
                        .retain(|id, _| living.contains(id));
                    // So does its native Octane server (ADR 0028).
                    for id in native_octane.project_ids() {
                        if !living.contains(&id) {
                            native_octane.stop(&id).await;
                        }
                    }
                }
                Err(e) => log::warn!("[Octane] Watchers of deleted projects not pruned: {e}"),
            }
            let podman = crate::infra::podman::PodmanCli::for_os(Platform::current().os);
            if let Err(e) = remove_orphans_recording(
                &podman,
                &pool,
                &mode_switch_lock,
                &startup_error,
                &project_errors,
            )
            .await
            {
                log::error!("[Projects] Watcher-deleted project's Units not removed: {e}");
            }
        })
    })
}

/// Debounce window of the native Octane watcher: short, so a burst of
/// editor saves drives ONE `octane:reload` (ADR 0018).
const OCTANE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(300);

/// Reconciles one project's native Octane watcher onto the settled state:
/// running only while the PROJECT has Octane enabled and either runs its
/// native Octane server (ADR 0028) or is in Container mode with its
/// recorded desired state ON (ADR 0018, ADR 0025). Every step is
/// local and fast, so the mode switch lock is held across the whole
/// reconciliation. `Err` means the watcher SHOULD run but could not start:
/// the caller surfaces it, the UI must not promise save-triggered reloads
/// with no watcher running (review of PR #64).
pub(crate) async fn reconcile_octane_watcher(
    state: &AppState,
    project_id: &str,
) -> ServiceResult<()> {
    let _guard = state.mode_switch_lock.lock().await;
    let reference_dir = match paths::units_reference_dir() {
        Ok(dir) => dir,
        Err(e) => {
            log::warn!("[Octane] Unit paths unavailable, watcher of {project_id} stopped: {e}");
            state
                .projects
                .octane_watchers
                .write()
                .await
                .remove(project_id);
            return Ok(());
        }
    };
    reconcile_octane_watcher_at(state, project_id, &reference_dir).await
}

/// [`reconcile_octane_watcher`] with the reference directory resolved: for
/// callers holding the mode switch lock (the project gestures, the startup
/// rollout) and for tests. Fallible reads fail closed, an indeterminate
/// state stops the watcher: a spurious reload against a stopped pod is
/// worse than a missed one, which the next save simply retries after the
/// state settles. `Err` is reserved for a watcher that SHOULD run but could
/// not start (review of PR #64).
pub(crate) async fn reconcile_octane_watcher_at(
    state: &AppState,
    project_id: &str,
    reference_dir: &std::path::Path,
) -> ServiceResult<()> {
    let watchers = &state.projects.octane_watchers;
    let project = match state.projects.service.get_project(project_id).await {
        Ok(project) => project,
        Err(e) => {
            log::warn!("[Octane] Project {project_id} unreadable, watcher stopped: {e}");
            watchers.write().await.remove(project_id);
            return Ok(());
        }
    };
    use crate::domain::services::mode::octane::OctaneServer;
    if !project.octane {
        watchers.write().await.remove(project_id);
        return Ok(());
    }
    // A native project reloads its own Octane server on the host, where
    // there is one (ADR 0028), and execs nothing into a pod (ADR 0025).
    let server = if crate::commands::services::native_octane::wants_native_octane(&project) {
        OctaneServer::Native
    } else if project.mode == DevMode::Container {
        OctaneServer::Pod
    } else {
        watchers.write().await.remove(project_id);
        return Ok(());
    };
    if server == OctaneServer::Pod {
        let recorded = match projects::recorded_state(&state.db, project_id, reference_dir).await {
            Ok(recorded) => recorded,
            Err(e) => {
                log::warn!(
                    "[Octane] Recorded state of {} unreadable, watcher stopped: {e}",
                    project.name
                );
                watchers.write().await.remove(project_id);
                return Ok(());
            }
        };
        if recorded != Some(true) {
            watchers.write().await.remove(project_id);
            return Ok(());
        }
    }
    let mut watchers = watchers.write().await;
    if let Some(existing) = watchers.get(project_id)
        && existing.server() == server
    {
        // The running callback keeps its own filter fresh on octane.php
        // edits; this comparison is the backstop for a list changed while
        // no watcher event fired (a config swapped from outside the tree's
        // event stream). Same list: nothing to do.
        let fresh = crate::domain::services::mode::octane::octane_watch_paths(
            std::path::Path::new(&project.path),
        );
        if existing.watch_entries() == fresh {
            return Ok(());
        }
    }
    // A watcher on another list, or reloading the other server, goes.
    watchers.remove(project_id);
    let slug = projects::slug_from_local_url(&project).inspect_err(|e| {
        log::warn!(
            "[Octane] Slug of {} unusable, watcher not started: {e}",
            project.name
        );
    })?;
    let path = std::path::PathBuf::from(&project.path);
    let reload: crate::domain::services::mode::octane::OctaneReload = match server {
        OctaneServer::Pod => {
            let podman = state.podman;
            let slug = slug.clone();
            let path = path.clone();
            std::sync::Arc::new(move || {
                let slug = slug.clone();
                let path = path.clone();
                Box::pin(async move {
                    crate::domain::services::mode::octane::reload_octane(
                        &podman,
                        Platform::current(),
                        &slug,
                        &path,
                    )
                    .await
                })
            })
        }
        OctaneServer::Native => {
            let pool = state.db.clone();
            let project_id = project_id.to_string();
            std::sync::Arc::new(move || {
                let pool = pool.clone();
                let project_id = project_id.clone();
                Box::pin(async move {
                    crate::commands::services::native_octane::reload_native_octane(
                        &pool,
                        &project_id,
                    )
                    .await
                })
            })
        }
    };
    // A refused watch (a vanished tree, an exhausted handle budget)
    // surfaces: reporting success would promise save-triggered reloads
    // with no watcher running (review of PR #64).
    let handle = crate::domain::services::mode::octane::start_octane_watcher(
        reload,
        slug,
        &path,
        OCTANE_DEBOUNCE,
    )
    .inspect_err(|e| log::warn!("[Octane] Watcher of {} not started: {e}", project.name))?
    .serving(server);
    watchers.insert(project_id.to_string(), handle);
    Ok(())
}

/// Reconciles EVERY project's Octane watcher, each on its own mode
/// (ADR 0025): the bulk epilogue of the startup rollout and of the
/// container reconciliation, run under the mode switch lock the caller
/// holds. An unreadable project listing changes nothing, the running
/// watchers were legitimately started, and the next gesture reconciles
/// again.
pub(crate) async fn reconcile_all_octane_watchers(state: &AppState) {
    match paths::units_reference_dir() {
        Ok(reference_dir) => reconcile_all_octane_watchers_at(state, &reference_dir).await,
        Err(e) => {
            log::warn!("[Octane] Unit paths unavailable, watchers stopped: {e}");
            state.projects.octane_watchers.write().await.clear();
        }
    }
}

/// [`reconcile_all_octane_watchers`] against the reference copies of
/// `reference_dir`.
async fn reconcile_all_octane_watchers_at(state: &AppState, reference_dir: &std::path::Path) {
    let projects = match state.projects.service.list_projects().await {
        Ok(projects) => projects,
        Err(e) => {
            log::warn!("[Octane] Projects not listed, watchers left as they are: {e}");
            return;
        }
    };
    let living: std::collections::HashSet<&str> = projects.iter().map(|p| p.id.as_str()).collect();
    state
        .projects
        .octane_watchers
        .write()
        .await
        .retain(|id, _| living.contains(id.as_str()));
    for project in &projects {
        // A bulk pass has no caller to surface a refused watch to: the
        // failure is recorded under ITS project, retryable from the
        // dashboard like any pod gesture failure (review of PR #64).
        if let Err(e) = reconcile_octane_watcher_at(state, &project.id, reference_dir).await {
            let failure: crate::error::AppError = e.into();
            state
                .record_project_reconciliation_error(&project.id, &failure)
                .await;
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

/// The project switch steps driven on the live application state.
struct AppProjectSwitchSteps<'a> {
    state: &'a AppState,
    project_id: &'a str,
}

impl ProjectSwitchSteps for AppProjectSwitchSteps<'_> {
    async fn ensure_container_runtime(&mut self) -> ServiceResult<()> {
        let state = self.state;
        // The Engine first: an unavailable one refuses the gesture before
        // anything is created.
        crate::domain::services::mode::engine::detect(&state.podman, Platform::current())
            .await
            .require_available()?;
        // Then the default Machine, created when absent, started when
        // stopped, reused otherwise, with the boot token written before
        // any boot is driven (issue #67).
        let unit_paths = paths::units_reference_dir().map_err(|e| {
            crate::domain::services::error::ServiceError::InitFailed(format!(
                "the app unit directories are unavailable: {e}"
            ))
        })?;
        crate::domain::services::mode::machine::reconcile_for_switch(
            &state.podman,
            &state.emitter,
            Some(&unit_paths),
        )
        .await?;
        // Last, the linger of a host that runs the Engine itself, turned on
        // when it is missing. A refusal never refuses the gesture: it stays
        // on the mode status as a warning.
        state.refresh_linger_warning().await;
        // And the system target every pod waits on, only read: an inactive
        // one delays the pods without refusing anything either.
        state.refresh_network_online_warning().await;
        // And the networking mode of a WSL Machine that was there before the
        // app, only read too: the gesture that changes it stops the Machine.
        state.refresh_user_mode_networking_warning().await;
        // And the transport of the Windows drives, read in the Machine the
        // reconciliation above left running: the gesture that changes it
        // stops every WSL distribution.
        state.refresh_drive_transport_warning().await;
        Ok(())
    }

    async fn probe_project_write(&mut self, pod: &ProjectPod) -> ServiceResult<()> {
        // The platform `ProjectPod::spec` builds the member for: the probe
        // and the member name the project tree from the same value.
        probe::probe_project_write(
            &self.state.podman,
            Platform::current(),
            &pod.path,
            &pod.image,
        )
        .await
    }

    async fn stop_project_tunnel(&mut self) {
        // Its Caddyfile goes with it: the shared `projects/*` import would
        // keep serving a php_fastcgi block for a project now running in a
        // pod. Best effort, a tunnel that will not die surfaces nowhere
        // useful, and the project's own file is rewritten right after.
        let state = self.state;
        match state.projects.service.get_project(self.project_id).await {
            Ok(project) => {
                crate::commands::services::cloudflared::teardown_project_tunnel(state, &project)
                    .await;
            }
            Err(e) => log::warn!(
                "[Mode] Project {} unreadable, its tunnel is left alone: {e}",
                self.project_id
            ),
        }
    }

    async fn stop_native_octane(&mut self) {
        self.state.projects.processes.stop(self.project_id, None);
        match self
            .state
            .projects
            .service
            .get_project(self.project_id)
            .await
        {
            Ok(project) => {
                crate::commands::services::native_octane::stop_native_octane(self.state, &project)
                    .await;
            }
            // Without its row, the server of this launch stops all the same.
            Err(e) => {
                log::warn!("[Octane] Project not read, its ports left as they are: {e}");
                self.state
                    .projects
                    .native_octane
                    .stop(self.project_id)
                    .await;
            }
        }
    }

    async fn start_native_octane(&mut self) -> ServiceResult<()> {
        // A FrankenPHP the preflight did not install, Octane turned on after
        // it read the flag, is not downloaded under the mode lock: the
        // project is served by its PHP-FPM, and its server starts once the
        // switch is done (ADR 0028).
        if let Ok(project) = self
            .state
            .projects
            .service
            .get_project(self.project_id)
            .await
            && !crate::commands::services::native_octane::frankenphp_ready(self.state, &project)
                .await
        {
            crate::commands::services::native_octane::fall_back_to_fpm(self.state, &project).await;
            return Ok(());
        }
        let Err(failure) = crate::commands::services::native_octane::reconcile_native_octane(
            self.state,
            self.project_id,
        )
        .await
        else {
            return Ok(());
        };
        // As a failed Octane gesture does: the flag goes off, and the
        // project stays on the PHP-FPM this switch started for it.
        if let Err(e) = self
            .state
            .projects
            .service
            .set_octane(self.project_id, false)
            .await
        {
            return Err(ServiceError::InitFailed(format!(
                "{failure}; Octane could not be turned off: {e}"
            )));
        }
        if let Err(e) = crate::commands::services::native_octane::reconcile_native_octane(
            self.state,
            self.project_id,
        )
        .await
        {
            log::warn!("[Octane] The server that did not start was not cleared: {e}");
        }
        Err(failure)
    }

    async fn ensure_project_fpm(&mut self, php_version: &str) -> ServiceResult<()> {
        php::start_fpm_internal(php_version, self.state.php.running_fpm.clone()).await
    }

    async fn apply_project_proxy(&mut self) -> ServiceResult<()> {
        caddy::reconcile_and_reload_project(
            &self.state.db,
            self.project_id,
            self.state.caddy.running.clone(),
        )
        .await
    }

    async fn native_builds(&mut self, asked: SharedUse) -> NativeBuilds {
        native_builds_or_served(self.state, asked).await
    }

    async fn orphan_sweep_completed(&mut self) {
        // The global sweep succeeded: any pending Cleanup-owned failure is
        // resolved by it, Startup failures are unrelated and stay (review
        // of PR #63).
        let mut slot = self.state.startup_reconciliation_error.write().await;
        if matches!(
            slot.as_ref(),
            Some(e) if e.source == crate::state::ReconciliationErrorSource::Cleanup
        ) {
            *slot = None;
        }
    }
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
mod tests {
    use super::*;
    use crate::domain::projects::model::CreateProjectRequest;
    use crate::domain::projects::repository::SqliteProjectRepository;
    use crate::domain::units::catalog::{self, ProjectPodSpec};
    use crate::domain::units::quadlet::Quadlet;
    use crate::shared::event_emitter::EventEmitter;
    use sqlx::SqlitePool;
    use std::sync::Arc;

    fn not_found() -> ServiceResult<()> {
        Err(crate::domain::services::error::ServiceError::Infra(
            crate::infra::error::InfraError::NotFound("metadata.json".to_string()),
        ))
    }

    #[tokio::test]
    async fn a_probe_that_never_answers_is_an_open_question_within_its_deadline() {
        // A host that accepts the connection and stalls must not hold a
        // form or a mode menu for the download client's own minutes: the
        // probe is dropped at its deadline, and says nothing of the platform.
        let deadline = std::time::Duration::from_millis(20);
        let started = std::time::Instant::now();
        let stalled = std::future::pending::<ServiceResult<()>>();
        assert!(platform_serves_within(deadline, stalled).await);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[tokio::test]
    async fn a_probe_answered_in_time_keeps_its_answer() {
        let deadline = std::time::Duration::from_secs(5);
        assert!(platform_serves_within(deadline, async { Ok(()) }).await);
        assert!(!platform_serves_within(deadline, async { not_found() }).await);
    }

    fn test_state(pool: SqlitePool) -> AppState {
        let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
        AppState::new(pool, emitter)
    }

    #[sqlx::test]
    async fn the_drive_transport_is_read_again_each_time_the_machine_comes_up(pool: SqlitePool) {
        // The repair of the 9p warning restarts the Machine while the app
        // runs: the first poll that sees it running again reads the
        // transport, and the polls after it read nothing more.
        let state = test_state(pool);
        assert!(state.machine_came_up(true));
        assert!(!state.machine_came_up(true));
        assert!(!state.machine_came_up(false));
        assert!(!state.machine_came_up(false));
        assert!(state.machine_came_up(true));
        assert!(!state.machine_came_up(true));
    }

    #[sqlx::test]
    async fn a_php_line_with_no_native_build_keeps_the_project_in_its_pod(pool: SqlitePool) {
        // The whole command path, not the plan alone: a Native gesture the
        // developer validated is still refused before anything moves when
        // no PHP-FPM could serve the project, and the project stays in the
        // Container mode it was in (ADR 0025).
        use crate::domain::services::core::versioned_runtime::RuntimeMetadata;
        // The plan reads the reference copies under the app data directory,
        // set once per process: any empty one holds no pod of this project.
        if paths::app_data_dir().is_err() {
            paths::init_test_app_data_dir(tempfile::tempdir().expect("app data").keep());
        }
        let state = test_state(pool);
        let tree = tempfile::tempdir().expect("project tree");
        std::fs::write(tree.path().join(".env"), "").expect("write .env");
        let repo = SqliteProjectRepository::new(state.db.clone());
        let project = repo
            .create(
                CreateProjectRequest {
                    name: "legacy".into(),
                    path: tree.path().display().to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Container,
                    container_born_on: false,
                    octane: false,
                },
                "https://legacy.dev.localhost",
                "5.6",
            )
            .await
            .expect("create project");
        // Both metadata caches seeded: no network read. 5.6 is listed past
        // its end of life, which no fresh read would change.
        *state.datastore.service.metadata_cache().write().await = Some(ServicesMetadata::default());
        *state.php.service.metadata_cache().write().await = Some(
            [(
                "5.6".to_string(),
                PhpVersionMeta {
                    latest: "5.6.40".to_string(),
                    filename: "php-5.6.tar.gz".to_string(),
                    sha256: "sha".to_string(),
                    is_eol: true,
                },
            )]
            .into(),
        );

        let refused = set_mode(&state, &project.id, DevMode::Native, true).await;
        assert!(
            matches!(
                refused,
                Err(crate::error::AppError::Service(ServiceError::PhpEndOfLifeNatively { ref version }))
                    if version == "5.6"
            ),
            "{refused:?}"
        );
        let after = repo.get_by_id(&project.id).await.expect("read project");
        assert_eq!(after.mode, DevMode::Container);
        assert_eq!(after.php_version, "5.6");
    }

    #[sqlx::test]
    async fn a_native_gesture_waits_for_a_php_removal_in_progress(pool: SqlitePool) {
        // The plan checks the project's PHP line while the project is still
        // a container project, which a removal leaves alone: the gesture
        // reads nothing before the removal that holds the gate is done, so
        // it never commits Native on a line deleted after its plan.
        use crate::domain::services::core::versioned_runtime::RuntimeMetadata;
        if paths::app_data_dir().is_err() {
            paths::init_test_app_data_dir(tempfile::tempdir().expect("app data").keep());
        }
        let state = test_state(pool);
        let tree = tempfile::tempdir().expect("project tree");
        std::fs::write(tree.path().join(".env"), "").expect("write .env");
        let project = SqliteProjectRepository::new(state.db.clone())
            .create(
                CreateProjectRequest {
                    name: "waiting".into(),
                    path: tree.path().display().to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Container,
                    container_born_on: false,
                    octane: false,
                },
                "https://waiting.dev.localhost",
                "5.6",
            )
            .await
            .expect("create project");
        *state.datastore.service.metadata_cache().write().await = Some(ServicesMetadata::default());
        // A line listed past its end of life: refused from the cache alone,
        // with no network read.
        *state.php.service.metadata_cache().write().await = Some(
            [(
                "5.6".to_string(),
                PhpVersionMeta {
                    latest: "5.6.40".to_string(),
                    filename: "php-5.6.tar.gz".to_string(),
                    sha256: "sha".to_string(),
                    is_eol: true,
                },
            )]
            .into(),
        );

        let removal = state.php.native_line_gate.write().await;
        let waiting = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            set_mode(&state, &project.id, DevMode::Native, true),
        )
        .await;
        assert!(waiting.is_err(), "the gesture ran during the removal");
        drop(removal);

        let refused = set_mode(&state, &project.id, DevMode::Native, true).await;
        assert!(
            matches!(
                refused,
                Err(crate::error::AppError::Service(ServiceError::PhpEndOfLifeNatively { ref version }))
                    if version == "5.6"
            ),
            "{refused:?}"
        );
    }

    #[sqlx::test]
    async fn a_php_version_change_waits_for_a_native_gesture_in_progress(pool: SqlitePool) {
        // A gesture making the project native installs the line its plan
        // read, then writes the mode: a version changed in between would be
        // committed native on a line nothing installed, so the change waits
        // for the gesture that holds the gate.
        let state = test_state(pool);
        let tree = tempfile::tempdir().expect("project tree");
        let project = SqliteProjectRepository::new(state.db.clone())
            .create(
                CreateProjectRequest {
                    name: "changing".into(),
                    path: tree.path().display().to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Container,
                    container_born_on: false,
                    octane: false,
                },
                "https://changing.dev.localhost",
                "8.4",
            )
            .await
            .expect("create project");

        let gesture = state.php.native_line_gate.read().await;
        let waiting = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            crate::commands::projects::persist_php_version(&state, &project.id, "changing", "8.5"),
        )
        .await;
        assert!(waiting.is_err(), "the version changed during the gesture");
        drop(gesture);

        let changed =
            crate::commands::projects::persist_php_version(&state, &project.id, "changing", "8.5")
                .await
                .expect("the change lands once the gesture is done");
        assert_eq!(changed.php_version, "8.5");
    }

    #[sqlx::test]
    async fn the_app_runs_podman_over_the_channel_the_pod_specs_are_built_for(pool: SqlitePool) {
        // The write probe reads the user of the PHP member off the channel
        // of this handle, and the pod spec off the channel of the current
        // platform: one channel behind both keeps the probe and the member
        // under the same user (ADR 0014).
        use crate::infra::podman::PodmanPort;
        let state = test_state(pool);
        assert_eq!(state.podman.channel(), Platform::current().podman_channel());
    }

    /// Writes the reference copy of alpha's pod file, `enabled` deciding
    /// the recorded desired state ([`Install`] present or not, ADR 0017).
    fn write_pod_copy(
        reference_dir: &std::path::Path,
        tree: &std::path::Path,
        volume_key: &str,
        enabled: bool,
    ) {
        let spec = ProjectPodSpec {
            slug: "alpha",
            path: tree.to_str().unwrap(),
            webroot: tree.to_str().unwrap(),
            php_image: catalog::frankenphp_image("8.4").unwrap(),
            php_config: crate::domain::services::php::model::PhpConfig::default(),
            container_port: 20001,
            enabled,
            octane: true,
            volume_key,
            host: Platform::MACOS_ARM64.pod_host(),
            database: None,
            cache: None,
            typesense: false,
            typesense_member: None,
            s3_endpoint: None,
            garage_member: None,
            reverb: None,
        };
        std::fs::write(
            reference_dir.join(catalog::project_pod_file_name("alpha")),
            catalog::project_pod(&spec).render(),
        )
        .expect("write pod reference copy");
    }

    #[sqlx::test]
    async fn octane_watcher_follows_the_project_mode_flag_and_recorded_state(pool: SqlitePool) {
        // The watcher of a pod runs ONLY with all three conditions met, the
        // PROJECT in Container mode, Octane enabled, project switched on, and
        // is stopped by losing any one of them (ADR 0018, ADR 0025). A native
        // project with Octane on gets one that reloads its own server, where
        // native Octane runs (ADR 0028).
        use crate::domain::services::mode::octane::OctaneServer;
        let server = |state: &AppState, id: &str| {
            let watchers = state.projects.octane_watchers.try_read().expect("unlocked");
            watchers.get(id).map(|handle| handle.server())
        };
        let state = test_state(pool);
        let tree = tempfile::tempdir().expect("project tree");
        let repo = SqliteProjectRepository::new(state.db.clone());
        let project = repo
            .create(
                CreateProjectRequest {
                    name: "alpha".into(),
                    path: tree.path().display().to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Container,
                    container_born_on: false,
                    octane: true,
                },
                "https://alpha.dev.localhost",
                "8.4",
            )
            .await
            .expect("create project");
        let volume_key = projects::volume_key(&project.id).expect("usable id");
        let reference = tempfile::tempdir().expect("reference dir");

        // Recorded ON + Octane + Container: the watcher runs.
        write_pod_copy(reference.path(), tree.path(), &volume_key, true);
        reconcile_octane_watcher_at(&state, &project.id, reference.path())
            .await
            .expect("reconcile");
        assert!(
            state
                .projects
                .octane_watchers
                .read()
                .await
                .contains_key(&project.id),
            "watcher must run for an ON container octane project"
        );

        assert_eq!(server(&state, &project.id), Some(OctaneServer::Pod));

        // The project switched to Native trades it for the watcher of its
        // own server.
        repo.set_mode(&project.id, DevMode::Native)
            .await
            .expect("set mode");
        reconcile_octane_watcher_at(&state, &project.id, reference.path())
            .await
            .expect("reconcile");
        assert_eq!(server(&state, &project.id), Some(OctaneServer::Native));
        // Octane off on a native project: none.
        repo.set_octane(&project.id, false)
            .await
            .expect("set octane");
        reconcile_octane_watcher_at(&state, &project.id, reference.path())
            .await
            .expect("reconcile");
        assert!(state.projects.octane_watchers.read().await.is_empty());
        repo.set_octane(&project.id, true)
            .await
            .expect("set octane");
        repo.set_mode(&project.id, DevMode::Container)
            .await
            .expect("set mode");

        // Recorded OFF: no watcher, even for a container project.
        write_pod_copy(reference.path(), tree.path(), &volume_key, false);
        reconcile_octane_watcher_at(&state, &project.id, reference.path())
            .await
            .expect("reconcile");
        assert!(state.projects.octane_watchers.read().await.is_empty());

        // Recorded ON again but Octane disabled on the row: no watcher.
        write_pod_copy(reference.path(), tree.path(), &volume_key, true);
        repo.set_octane(&project.id, false)
            .await
            .expect("set octane");
        reconcile_octane_watcher_at(&state, &project.id, reference.path())
            .await
            .expect("reconcile");
        assert!(state.projects.octane_watchers.read().await.is_empty());
    }

    #[sqlx::test]
    async fn a_changed_watch_list_rebuilds_the_running_watcher(pool: SqlitePool) {
        // The running callback filters on the entries captured at start: an
        // edited config/octane.php must rebuild the watcher at the next
        // reconciliation, not leave it on the stale list (review of PR #64).
        let state = test_state(pool);
        let tree = tempfile::tempdir().expect("project tree");
        let repo = SqliteProjectRepository::new(state.db.clone());
        let project = repo
            .create(
                CreateProjectRequest {
                    name: "alpha".into(),
                    path: tree.path().display().to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Container,
                    container_born_on: false,
                    octane: true,
                },
                "https://alpha.dev.localhost",
                "8.4",
            )
            .await
            .expect("create project");
        let volume_key = projects::volume_key(&project.id).expect("usable id");
        let reference = tempfile::tempdir().expect("reference dir");
        write_pod_copy(reference.path(), tree.path(), &volume_key, true);

        reconcile_octane_watcher_at(&state, &project.id, reference.path())
            .await
            .expect("reconcile");
        {
            let watchers = state.projects.octane_watchers.read().await;
            let handle = watchers.get(&project.id).expect("watcher running");
            assert_eq!(
                handle.watch_entries(),
                crate::domain::services::mode::octane::OCTANE_DEFAULT_WATCH
            );
        }

        std::fs::create_dir(tree.path().join("config")).expect("mkdir config");
        std::fs::write(
            tree.path().join("config/octane.php"),
            "<?php return ['watch' => ['app', 'modules']];\n",
        )
        .expect("write octane config");
        reconcile_octane_watcher_at(&state, &project.id, reference.path())
            .await
            .expect("reconcile");
        let watchers = state.projects.octane_watchers.read().await;
        let handle = watchers.get(&project.id).expect("watcher still running");
        assert_eq!(handle.watch_entries(), ["app", "modules"]);
    }

    #[sqlx::test]
    async fn a_watcher_that_cannot_start_surfaces_instead_of_reporting_octane_live(
        pool: SqlitePool,
    ) {
        // FSEvents can refuse the watch (a vanished tree, an exhausted
        // handle budget): the reconciliation must return the failure so the
        // gesture surfaces it as a retryable error instead of promising
        // save-triggered reloads with no watcher running (review of
        // PR #64).
        let state = test_state(pool);
        let tree = tempfile::tempdir().expect("project tree");
        let repo = SqliteProjectRepository::new(state.db.clone());
        let project = repo
            .create(
                CreateProjectRequest {
                    name: "alpha".into(),
                    path: tree.path().join("gone").display().to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Container,
                    container_born_on: false,
                    octane: true,
                },
                "https://alpha.dev.localhost",
                "8.4",
            )
            .await
            .expect("create project");
        let volume_key = projects::volume_key(&project.id).expect("usable id");
        let reference = tempfile::tempdir().expect("reference dir");
        write_pod_copy(reference.path(), tree.path(), &volume_key, true);

        let outcome = reconcile_octane_watcher_at(&state, &project.id, reference.path()).await;
        assert!(outcome.is_err(), "a refused watch must surface");
        assert!(state.projects.octane_watchers.read().await.is_empty());
    }

    #[sqlx::test]
    async fn bulk_reconciliation_moves_the_watcher_of_a_project_gone_native(pool: SqlitePool) {
        // The pod's watcher goes with the pod. A native project with Octane
        // on gets one that reloads its own server where native Octane runs
        // (ADR 0028), and none once Octane is off.
        use crate::domain::services::mode::octane::OctaneServer;
        let server = |state: &AppState, id: &str| {
            let watchers = state.projects.octane_watchers.try_read().expect("unlocked");
            watchers.get(id).map(|handle| handle.server())
        };
        let state = test_state(pool);
        let tree = tempfile::tempdir().expect("project tree");
        let repo = SqliteProjectRepository::new(state.db.clone());
        let project = repo
            .create(
                CreateProjectRequest {
                    name: "alpha".into(),
                    path: tree.path().display().to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Container,
                    container_born_on: false,
                    octane: true,
                },
                "https://alpha.dev.localhost",
                "8.4",
            )
            .await
            .expect("create project");
        let volume_key = projects::volume_key(&project.id).expect("usable id");
        let reference = tempfile::tempdir().expect("reference dir");
        write_pod_copy(reference.path(), tree.path(), &volume_key, true);
        reconcile_octane_watcher_at(&state, &project.id, reference.path())
            .await
            .expect("reconcile");
        assert_eq!(server(&state, &project.id), Some(OctaneServer::Pod));

        repo.set_mode(&project.id, DevMode::Native)
            .await
            .expect("set mode");
        reconcile_all_octane_watchers_at(&state, reference.path()).await;
        assert_eq!(server(&state, &project.id), Some(OctaneServer::Native));

        repo.set_octane(&project.id, false)
            .await
            .expect("set octane");
        reconcile_all_octane_watchers_at(&state, reference.path()).await;
        assert!(state.projects.octane_watchers.read().await.is_empty());
    }
}
