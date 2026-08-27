//! Tauri commands for mode management.

use tauri::State;

use crate::AppState;
use crate::domain::services::caddy;
use crate::domain::services::error::Result as ServiceResult;
use crate::domain::services::mode::Platform;
use crate::domain::services::mode::manager::{
    ProjectSwitch, get_mode_status as get_status, observable_units,
    stop_native_services_except_proxy, switch_project, switch_to_container, switch_to_native,
};
use crate::domain::services::mode::model::{
    ModeStatus, ModeSwitchSteps, NativeStopHandles, ProjectSwitchSteps, UnitPaths,
};
use crate::domain::services::mode::projects::ProjectPod;
use crate::domain::services::mode::{probe, projects, units};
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
    // carries it to the dashboard — in EVERY mode: a Native switch whose
    // container stop keeps failing is a pending NATIVE reconciliation, and
    // hiding it would leave both stacks running with no signal (review of
    // PR #63). A successful Native switch clears the slot, so no stale
    // Container error bleeds over.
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
    // banner — the smallest project id, deterministically, until its own
    // repair clears it (review of PR #63). Pod gesture failures surface in
    // Container mode, where their retry lives; the mode-race creation
    // debts surface in EVERY mode — a Container creation finished in
    // Native must warn from Native, where its repair starts (review of
    // PR #63).
    if status.startup_reconciliation_error.is_none() {
        let in_container = status.current_mode == DevMode::Container;
        let projects = state.project_reconciliation_errors.read().await;
        status.startup_reconciliation_error = projects
            .iter()
            .filter(|(_, e)| {
                in_container || e.scope != crate::state::ProjectErrorScope::PodReconciliation
            })
            .min_by(|a, b| a.0.cmp(b.0))
            .map(|(_, e)| e.value.clone());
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
            match switch_to_native(
                &state.podman,
                &app_unit_paths()?,
                &state.db,
                &state.emitter,
                &mut steps,
            )
            .await
            {
                Ok(()) => {
                    // A completed Native switch resolves any pending
                    // reconciliation — its own stop ran, and a leftover
                    // Container error would now bleed into the Native
                    // banner the status exposes in every mode (review of
                    // PR #63). The PHP mutation debt lives in its own
                    // slot and is untouched by this purge (review of
                    // PR #63).
                    *state.startup_reconciliation_error.write().await = None;
                    // A completed Native switch is exactly what a
                    // Native-creation debt was waiting for: the native
                    // singletons can run again — resolved, in memory AND
                    // on the row, or a relaunch would resurrect the debt
                    // (review of PR #63). Pod gesture failures,
                    // Container-creation debts and deletion replays stay:
                    // this switch drove no pod and deleted nothing.
                    let resolved: Vec<String> = state
                        .project_reconciliation_errors
                        .read()
                        .await
                        .iter()
                        .filter(|(_, e)| {
                            e.scope == crate::state::ProjectErrorScope::NativeCreationDebt
                        })
                        .map(|(id, _)| id.clone())
                        .collect();
                    for id in resolved {
                        // The in-memory entry only goes once the DURABLE
                        // copy is cleared: removed first, a failed clear
                        // would resurrect a repaid debt at the next launch
                        // with nothing left to retry it (review of
                        // PR #63). A failed clear keeps the entry, its
                        // message now naming the stale persisted copy.
                        match state.projects.service.set_creation_debt(&id, None).await {
                            Ok(()) => {
                                state
                                    .project_reconciliation_errors
                                    .write()
                                    .await
                                    .remove(&id);
                            }
                            Err(e) => {
                                log::warn!("[Mode] Creation debt of {id} not cleared: {e}");
                                let chained: crate::error::AppError =
                                    crate::domain::services::error::ServiceError::InitFailed(
                                        format!(
                                            "the creation debt is repaid but its persisted copy \
                                             could not be cleared and will reappear at the next \
                                             launch: {e}"
                                        ),
                                    )
                                    .into();
                                if let Ok(value) = serde_json::to_value(&chained) {
                                    state.project_reconciliation_errors.write().await.insert(
                                        id.clone(),
                                        crate::state::ProjectReconciliationError {
                                            scope:
                                                crate::state::ProjectErrorScope::NativeCreationDebt,
                                            value,
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
                // The mode is already persisted and the natives started: a
                // remount loses the mutation error, and the durable token
                // only helps at the next relaunch — the slot keeps the
                // same-mode retry visible NOW (review of PR #63).
                Err(failure) => {
                    let app_error: crate::error::AppError = failure.into();
                    state.record_startup_reconciliation_error(&app_error).await;
                    return Err(app_error);
                }
            }
        }
        DevMode::Container => {
            match switch_to_container(
                &state.podman,
                Platform::current(),
                &app_unit_paths()?,
                &state.db,
                &state.emitter,
                &mut steps,
            )
            .await
            {
                Ok(()) => {
                    // The switch's explicit start gestures repaired any pod
                    // a lost Machine boot left down: the inventory-unread
                    // token, which kept that possibility persisted at every
                    // launch, is consumed by this user gesture (review of
                    // PR #63). A token that cannot be removed fails the
                    // switch: reporting success would leave every later
                    // launch re-publishing an error the advertised retry
                    // can never clear (review of PR #63). The per-project
                    // gesture failures are resolved the same way — every
                    // switched-on pod was redeposited and started by this
                    // switch.
                    if let Err(e) = crate::domain::services::mode::projects::clear_inventory_unread(
                        &app_unit_paths()?.reference_dir,
                    ) {
                        let failure: crate::error::AppError =
                            crate::domain::services::error::ServiceError::InitFailed(format!(
                                "the inventory-unread token could not be cleared: {e}"
                            ))
                            .into();
                        state.record_startup_reconciliation_error(&failure).await;
                        return Err(failure);
                    }
                    // Only the projects the switch actually reconciled are
                    // cleared: a row whose tree was missing was SKIPPED by
                    // the resolution — its pod was neither redeposited nor
                    // started, and its recovery entry must survive this
                    // success (review of PR #63). An unreadable listing
                    // clears nothing, conservatively. Only pod gesture
                    // failures are repaired by this bulk switch: a
                    // Container-creation debt names a project born OFF —
                    // the switch deposits it OFF and runs nothing for it,
                    // its skipped migrations staying missing — a
                    // Native-creation debt names singletons no pod
                    // carries, and a deletion replay is only resolved by
                    // the deletion finishing (review of PR #63).
                    match state.projects.service.list_projects().await {
                        Ok(projects) => {
                            let unrepaired: std::collections::HashSet<&str> = projects
                                .iter()
                                .filter(|p| !std::path::Path::new(&p.path).exists())
                                .map(|p| p.id.as_str())
                                .collect();
                            state
                                .project_reconciliation_errors
                                .write()
                                .await
                                .retain(|id, e| {
                                    unrepaired.contains(id.as_str())
                                        || e.scope
                                            != crate::state::ProjectErrorScope::PodReconciliation
                                });
                        }
                        Err(e) => {
                            log::warn!("[Mode] Project errors not pruned after the switch: {e}");
                        }
                    }
                }
                // images_ready may already have cleared a pending
                // reconciliation error before the probes and the rollout: a
                // switch failing past that point re-persists its failure,
                // or the banner would be gone the moment the mutation state
                // resets while the reconciliation never completed (review
                // of PR #63).
                Err(failure) => {
                    let app_error: crate::error::AppError = failure.into();
                    state.record_startup_reconciliation_error(&app_error).await;
                    return Err(app_error);
                }
            }
        }
    }
    Ok(())
}

/// Journal of one Spin Unit service (e.g. `mailpit.service`, or a project
/// pod's `spin-<slug>-pod.service`), most recent lines. The name is
/// validated in the domain against the observable Units — the static
/// catalog plus the deposited project pods —: it ends up on a remote shell
/// command line, nothing user-supplied may reach it.
#[tauri::command]
#[specta::specta]
pub async fn get_unit_logs(state: State<'_, AppState>, service: String) -> Result<Vec<String>> {
    let unit_paths = app_unit_paths()?;
    // Unreadable reference copies degrade to the static catalog, exactly
    // like the status observation: the Mailpit journal does not depend on
    // the project references, only a project pod's does (review of PR #63).
    let observable = match observable_units(&unit_paths) {
        Ok(observable) => observable.into_iter().map(|o| o.unit).collect(),
        Err(e) => {
            log::warn!("[Mode] Deposited pods unreadable, static log allowlist only: {e}");
            units::delivered_units(&unit_paths)
        }
    };
    Ok(units::unit_logs(&state.podman, &observable, &service).await?)
}

/// Whether the project is switched on: the `[Install]` section of its
/// deposited pod file, read from the host reference copy (ADR 0017).
/// `None` means THIS project never deposited a pod — no file, or a file
/// pinned to another project's identity, as after a failed orphan cleanup
/// when a new project reuses a deleted one's hostname. The distinction
/// travels to the UI: a ghost's running service must not be presented as
/// this project's pod (review of PR #63).
#[tauri::command]
#[specta::specta]
pub async fn get_project_container_state(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Option<bool>> {
    Ok(projects::recorded_state(&state.db, &project_id, &paths::units_reference_dir()?).await?)
}

/// Switches one project on or off in Container mode (the interrupteur of
/// ADR 0017): redeposit with or without the `[Install]` section, then start
/// or stop the pod's service. Serialized with the mode switches; the pull of
/// a missing image runs before the lock, with progress events.
#[tauri::command]
#[specta::specta]
pub async fn set_project_container_state(
    state: State<'_, AppState>,
    project_id: String,
    enabled: bool,
) -> Result<()> {
    use crate::domain::services::error::ServiceError;
    match switch_project_container_state(&state, &project_id, Some(enabled)).await {
        // NotDeposited only exists for `desired: None` gestures; an
        // explicit gesture always deposits.
        Ok(ProjectSwitch::Applied | ProjectSwitch::NotDeposited) => {
            // A successful gesture resolves THIS project's pending failure
            // and no other's: each project keeps its own recovery signal
            // (review of PR #63).
            state.clear_project_reconciliation_error(&project_id).await;
            Ok(())
        }
        // The user's own gesture raced a completed switch to Native: say
        // so, instead of silently doing nothing.
        Ok(ProjectSwitch::NotInContainerMode) => Err(ServiceError::InvalidInput(
            "switching a project on or off is a Container mode gesture".into(),
        )
        .into()),
        // Superseded: a NEWER gesture completed while this one had the
        // lock released — nothing is pending, the freshest state stands,
        // and recording it would strand a banner the newer gesture's own
        // success cleanup already made moot (review of PR #63).
        Err(failure @ crate::error::AppError::Service(ServiceError::GestureSuperseded)) => {
            Err(failure)
        }
        Err(failure) => {
            // A partial gesture can have flipped the recorded state before
            // failing (ON deposited, then the start or the proxy broke):
            // the settled switch renders checked with no same-state retry
            // action, so the failure is recorded under ITS project —
            // independently per project, and only a confirmed NotFound
            // (the deletion race) suppresses it (review of PR #63).
            state
                .record_project_reconciliation_error(&project_id, &failure)
                .await;
            Err(failure)
        }
    }
}

/// [`set_project_container_state`] on a plain state reference, shared with
/// the creation flow: a project created through Spin in Container mode is
/// born switched on and deposits its Units at creation (ADR 0017).
pub(crate) async fn switch_project_container_state(
    state: &AppState,
    project_id: &str,
    desired: Option<bool>,
) -> Result<ProjectSwitch> {
    let mut steps = AppProjectSwitchSteps { state, project_id };
    Ok(switch_project(
        &crate::domain::services::mode::manager::ModeHandles {
            podman: &state.podman,
            unit_paths: &app_unit_paths()?,
            pool: &state.db,
            emitter: &state.emitter,
            mode_switch_lock: &state.mode_switch_lock,
        },
        project_id,
        desired,
        &mut steps,
    )
    .await?)
}

/// Removes the deposited Units of every project no longer in the database,
/// when the Container mode is active: driven by the deletion flows — a
/// deleted project's pod would otherwise keep running, hold its published
/// port and come back at every Machine boot. Serialized with the mode
/// switches, the mode re-read under the lock. In Native mode nothing
/// happens here: the Machine may be down, and the next switch to Container
/// removes the orphans anyway.
pub(crate) async fn remove_orphan_units_if_container(state: &AppState) -> Result<()> {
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
/// deleting command can never reach the sweep again — the failure lands in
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
            // unreadable listing skips the pruning — the next sweep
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
/// can run it too. The lock comes BEFORE any mode decision: a switch to
/// Container in flight has resolved its pods but not yet persisted the
/// mode, and an unlocked Native early-return would skip the cleanup while
/// that stale snapshot then deposits the deleted project (review of
/// PR #63). Waiting behind a running switch is the point: the deletion then
/// runs after the transition and removes anything it deposited. No startup
/// generation is bumped here: the deferred startup re-resolves its snapshot
/// unconditionally under this same lock, so it sees the removal — and a
/// per-project mutation must never discard the GLOBAL pull-failure signal
/// (review of PR #63).
async fn remove_orphans_serialized(
    podman: &crate::infra::podman::PodmanCli,
    pool: &sqlx::SqlitePool,
    mode_switch_lock: &tokio::sync::Mutex<()>,
) -> Result<()> {
    use crate::domain::settings::repository::get_dev_mode;
    let _mode_guard = mode_switch_lock.lock().await;
    if get_dev_mode(pool).await? != DevMode::Container {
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
/// failures persisted in the startup error slot — this path has no caller
/// to surface them to (review of PR #63).
pub(crate) fn deleted_project_cleanup(
    state: &AppState,
) -> crate::domain::projects::watcher::DeletedProjectCleanup {
    let pool = state.db.clone();
    let mode_switch_lock = state.mode_switch_lock.clone();
    let startup_error = state.startup_reconciliation_error.clone();
    let project_errors = state.project_reconciliation_errors.clone();
    std::sync::Arc::new(move || {
        let pool = pool.clone();
        let mode_switch_lock = mode_switch_lock.clone();
        let startup_error = startup_error.clone();
        let project_errors = project_errors.clone();
        Box::pin(async move {
            let podman = crate::infra::podman::PodmanCli::new();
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
        // so its obsolete failure can never slip in between. The PHP
        // mutation debt lives in its own slot, untouched here (review of
        // PR #63).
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

/// The project switch steps driven on the live application state.
struct AppProjectSwitchSteps<'a> {
    state: &'a AppState,
    project_id: &'a str,
}

impl ProjectSwitchSteps for AppProjectSwitchSteps<'_> {
    async fn probe_project_write(&mut self, pod: &ProjectPod) -> ServiceResult<()> {
        probe::probe_project_write(&self.state.podman, &pod.path, &pod.image).await
    }

    async fn apply_project_proxy(&mut self) -> ServiceResult<()> {
        caddy::reconcile_and_reload_project(
            &self.state.db,
            self.project_id,
            self.state.caddy.running.clone(),
        )
        .await
    }

    async fn orphan_sweep_completed(&mut self) {
        // The global sweep succeeded: any pending Cleanup-owned failure is
        // resolved by it — Startup failures are unrelated and stay (review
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
