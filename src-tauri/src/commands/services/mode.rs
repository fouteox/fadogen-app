//! Tauri commands for mode management.

use tauri::State;

use crate::AppState;
use crate::domain::services::caddy;
use crate::domain::services::cloudflared;
use crate::domain::services::core::ServiceId;
use crate::domain::services::error::Result as ServiceResult;
use crate::domain::services::mode::Platform;
use crate::domain::services::mode::manager::{
    ProjectSwitch, get_mode_status as get_status, observable_units, switch_project,
    switch_to_container, switch_to_native,
};
use crate::domain::services::mode::model::{
    ModeStatus, ModeSwitchSteps, ProjectSwitchSteps, UnitPaths,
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
            // Resolved BEFORE the watchers are touched: its failure leaves
            // the Container mode fully in place, watchers included (review
            // of PR #64).
            let unit_paths = app_unit_paths()?;
            // The Octane watchers stop BEFORE the pods do: the switch
            // persists Native early, and a save landing mid-switch must not
            // exec into a pod being stopped — fail closed; a failed switch
            // reconciles them back from the persisted mode below.
            state.projects.octane_watchers.write().await.clear();
            match switch_to_native(
                &state.podman,
                &unit_paths,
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
                    // A pre-commit failure left the Container mode fully in
                    // place: the watchers cleared above come back from the
                    // persisted mode (review of PR #64).
                    reconcile_octane_watchers_after_failed_switch(&state).await;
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
                        // The switch itself completed and its pods run:
                        // their watchers follow the persisted Container
                        // mode even though the token failure surfaces
                        // (review of PR #64).
                        reconcile_octane_watchers_after_failed_switch(&state).await;
                        return Err(failure);
                    }
                    // The machine-boot token is consumed the same way: the
                    // switch's explicit start gestures repaired any pod a
                    // lost boot left down. Unlike the inventory-unread
                    // token, a survivor publishes no error — it only
                    // re-schedules idempotent boot gestures at the next
                    // Container launch — so a clear failure is logged, not
                    // surfaced (issue #67).
                    if let Err(e) =
                        crate::domain::services::mode::projects::clear_machine_boot_pending(
                            &app_unit_paths()?.reference_dir,
                        )
                    {
                        log::warn!("[Mode] Machine-boot token not cleared: {e}");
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
                    // Every switched-on Octane project gets its native
                    // watcher, under the lock this command still holds
                    // (ADR 0018).
                    reconcile_all_octane_watchers_for_mode(&state, DevMode::Container).await;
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
                    // The switch can have committed Container and started
                    // pods before failing (a broken proxy reload): the
                    // watchers follow the PERSISTED mode, not the outcome
                    // (review of PR #64).
                    reconcile_octane_watchers_after_failed_switch(&state).await;
                    return Err(app_error);
                }
            }
        }
    }
    Ok(())
}

/// Journal of one Fadogen Unit service (e.g. `fadogen-network.service`, or a project
/// pod's `fadogen-<slug>-pod.service`), most recent lines. The name is
/// validated in the domain against the observable Units — the static
/// catalog plus the deposited project pods —: it ends up on a remote shell
/// command line, nothing user-supplied may reach it.
#[tauri::command]
#[specta::specta]
pub async fn get_unit_logs(state: State<'_, AppState>, service: String) -> Result<Vec<String>> {
    let unit_paths = app_unit_paths()?;
    // Unreadable reference copies degrade to the static catalog, exactly
    // like the status observation: the static catalog's journal does not
    // depend on the project references, only a project pod's does (review
    // of PR #63).
    let observable = match observable_units(&unit_paths) {
        Ok(observable) => observable.into_iter().map(|o| o.unit).collect(),
        Err(e) => {
            log::warn!("[Mode] Deposited pods unreadable, static log allowlist only: {e}");
            units::delivered_units()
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

/// Propagates a shared native service's port move to the Container-mode
/// projects: the pods whose PHP member pins an address resolved from that
/// service are redeposited and restarted, the only gesture that recreates a
/// container and so the only one that propagates a pinned variable
/// (issue #138). A service no pod follows costs nothing.
///
/// Best effort: a project whose gesture fails records its own banner, and
/// the next launch reconciles whatever is left — the reconciliation there
/// compares the same rendering.
pub(crate) async fn propagate_shared_service_port(state: &AppState, service: ServiceId) {
    if !projects::port_change_reaches_pods(service) {
        return;
    }
    // Nothing is deposited to reconcile outside the Container mode, and the
    // gesture below would refuse every project one by one anyway.
    if crate::domain::services::mode::get_current_mode(&state.db).await != DevMode::Container {
        return;
    }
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
        projects::ResolveScope::AlreadyDeposited,
    )
    .await
    {
        Ok(pods) => pods,
        Err(e) => {
            log::error!("[Mode] Pods not resolved after {service:?} moved its port: {e}");
            return;
        }
    };
    // Reverb is the only service a pod follows, so the pods that pin it are
    // exactly the ones this move reaches.
    for pod in pods.iter().filter(|pod| pod.reverb.is_some()) {
        if let Err(e) = switch_project_container_state(state, &pod.project_id, None).await {
            log::error!(
                "[Mode] Project {} not redeposited after {service:?} moved its port: {e}",
                pod.slug
            );
        }
    }
}

/// [`set_project_container_state`] on a plain state reference, shared with
/// the creation flow: a project created through Fadogen in Container mode is
/// born switched on and deposits its Units at creation (ADR 0017).
pub(crate) async fn switch_project_container_state(
    state: &AppState,
    project_id: &str,
    desired: Option<bool>,
) -> Result<ProjectSwitch> {
    let mut steps = AppProjectSwitchSteps { state, project_id };
    let switched = switch_project(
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
    .await;
    // The Octane watcher follows the state the gesture settled — including
    // a partial failure that flipped the recorded state before breaking:
    // reconciled from the actual recorded state either way (ADR 0018).
    let watcher = reconcile_octane_watcher(state, project_id).await;
    let switched = switched?;
    // The gesture itself settled, but a watcher that should run could not
    // start: surfaced like any post-deposit failure, so the caller records
    // a retryable error instead of promising save-triggered reloads with
    // no watcher running (review of PR #64).
    watcher?;
    Ok(switched)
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
    let octane_watchers = state.projects.octane_watchers.clone();
    std::sync::Arc::new(move || {
        let pool = pool.clone();
        let mode_switch_lock = mode_switch_lock.clone();
        let startup_error = startup_error.clone();
        let project_errors = project_errors.clone();
        let octane_watchers = octane_watchers.clone();
        Box::pin(async move {
            // A deleted project's Octane watcher dies with its row, or it
            // would keep firing execs at a pod being removed (ADR 0018). An
            // unreadable listing prunes nothing — the next gesture retries.
            match crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
                .get_all()
                .await
            {
                Ok(projects) => {
                    let living: std::collections::HashSet<String> =
                        projects.into_iter().map(|p| p.id).collect();
                    octane_watchers
                        .write()
                        .await
                        .retain(|id, _| living.contains(id));
                }
                Err(e) => log::warn!("[Octane] Watchers of deleted projects not pruned: {e}"),
            }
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

/// Debounce window of the native Octane watcher: short, so a burst of
/// editor saves drives ONE `octane:reload` (ADR 0018).
const OCTANE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(300);

/// Reconciles one project's native Octane watcher onto the settled state:
/// running only while the Container mode is active, the project has Octane
/// enabled and its recorded desired state is ON (ADR 0018). The mode is
/// read under the mode switch lock, and every step is local and fast, so
/// the lock is held across the whole reconciliation. `Err` means the
/// watcher SHOULD run but could not start: the caller surfaces it — the UI
/// must not promise save-triggered reloads with no watcher running (review
/// of PR #64).
pub(crate) async fn reconcile_octane_watcher(
    state: &AppState,
    project_id: &str,
) -> ServiceResult<()> {
    let _guard = state.mode_switch_lock.lock().await;
    let mode = match crate::domain::settings::repository::get_dev_mode(&state.db).await {
        Ok(mode) => mode,
        Err(e) => {
            // Fail closed: no watcher activity on an indeterminate mode.
            // The unreadable read surfaces through the gesture's own error
            // paths; the stopped watcher is the safe state, not a failure.
            log::warn!("[Octane] Mode unreadable, watcher of {project_id} stopped: {e}");
            state
                .projects
                .octane_watchers
                .write()
                .await
                .remove(project_id);
            return Ok(());
        }
    };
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
    reconcile_octane_watcher_at(state, project_id, mode, &reference_dir).await
}

/// [`reconcile_octane_watcher`] with the mode already decided and the
/// reference directory resolved: for callers holding the mode switch lock
/// (the mode switch, the startup rollout) and for tests. Fallible reads
/// fail closed — an indeterminate state stops the watcher: a spurious
/// reload against a stopped pod is worse than a missed one, which the next
/// save simply retries after the state settles. `Err` is reserved for a
/// watcher that SHOULD run but could not start (review of PR #64).
pub(crate) async fn reconcile_octane_watcher_at(
    state: &AppState,
    project_id: &str,
    mode: DevMode,
    reference_dir: &std::path::Path,
) -> ServiceResult<()> {
    let watchers = &state.projects.octane_watchers;
    if mode != DevMode::Container {
        watchers.write().await.remove(project_id);
        return Ok(());
    }
    let project = match state.projects.service.get_project(project_id).await {
        Ok(project) => project,
        Err(e) => {
            log::warn!("[Octane] Project {project_id} unreadable, watcher stopped: {e}");
            watchers.write().await.remove(project_id);
            return Ok(());
        }
    };
    if !project.octane {
        watchers.write().await.remove(project_id);
        return Ok(());
    }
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
    let mut watchers = watchers.write().await;
    if let Some(existing) = watchers.get(project_id) {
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
        watchers.remove(project_id);
    }
    let slug = projects::slug_from_local_url(&project).inspect_err(|e| {
        log::warn!(
            "[Octane] Slug of {} unusable, watcher not started: {e}",
            project.name
        );
    })?;
    let path = std::path::PathBuf::from(&project.path);
    let reload: crate::domain::services::mode::octane::OctaneReload = {
        let podman = state.podman;
        let slug = slug.clone();
        let path = path.clone();
        std::sync::Arc::new(move || {
            let slug = slug.clone();
            let path = path.clone();
            Box::pin(async move {
                crate::domain::services::mode::octane::reload_octane(&podman, &slug, &path).await
            })
        })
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
    .inspect_err(|e| log::warn!("[Octane] Watcher of {} not started: {e}", project.name))?;
    watchers.insert(project_id.to_string(), handle);
    Ok(())
}

/// The watcher epilogue of a FAILED mode switch: the switch may have
/// committed the mode — and driven pods — before failing (a broken proxy
/// reload after a completed Container rollout, a Native stop half done),
/// so the watchers follow the PERSISTED mode, re-read under the lock the
/// caller still holds; an unreadable mode fails closed (review of PR #64).
pub(crate) async fn reconcile_octane_watchers_after_failed_switch(state: &AppState) {
    match crate::domain::settings::repository::get_dev_mode(&state.db).await {
        Ok(mode) => reconcile_all_octane_watchers_for_mode(state, mode).await,
        Err(e) => {
            log::warn!("[Octane] Mode unreadable after a failed switch, watchers stopped: {e}");
            state.projects.octane_watchers.write().await.clear();
        }
    }
}

/// Reconciles EVERY project's Octane watcher for `mode`: the bulk epilogue
/// of the mode switch and the startup rollout, run under the mode switch
/// lock the caller holds. Any mode but Container clears the map wholesale;
/// an unreadable project listing changes nothing — the running watchers
/// were legitimately started, and the next gesture reconciles again.
pub(crate) async fn reconcile_all_octane_watchers_for_mode(state: &AppState, mode: DevMode) {
    if mode != DevMode::Container {
        state.projects.octane_watchers.write().await.clear();
        return;
    }
    let reference_dir = match paths::units_reference_dir() {
        Ok(dir) => dir,
        Err(e) => {
            log::warn!("[Octane] Unit paths unavailable, watchers stopped: {e}");
            state.projects.octane_watchers.write().await.clear();
            return;
        }
    };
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
        if let Err(e) = reconcile_octane_watcher_at(state, &project.id, mode, &reference_dir).await
        {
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
        php_settings_root: paths::php_settings_root()?,
    })
}

/// The mode switch steps driven on the live application state.
struct AppModeSwitchSteps<'a> {
    state: &'a AppState,
}

impl ModeSwitchSteps for AppModeSwitchSteps<'_> {
    async fn database_reconciliation_failed(
        &mut self,
        project_id: &str,
        failure: &crate::domain::services::error::ServiceError,
    ) {
        let error = crate::error::AppError::from(
            crate::domain::services::error::ServiceError::InitFailed(failure.to_string()),
        );
        self.state
            .record_project_reconciliation_error(project_id, &error)
            .await;
    }

    async fn stop_local_tunnels(&mut self) {
        // Their Caddyfiles go with them: the shared `projects/*` import
        // would keep serving a php_fastcgi block for a project the switch
        // moves into a pod.
        cloudflared::stop_all_tunnels_internal(self.state.tunnels.clone()).await;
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

    async fn probe_project_writes(&mut self, pods: &[&ProjectPod]) -> ServiceResult<()> {
        let targets: Vec<(&std::path::Path, &crate::domain::units::model::PinnedImage)> = pods
            .iter()
            .map(|pod| (pod.path.as_path(), &pod.image))
            .collect();
        probe::probe_project_writes(&self.state.podman, &targets).await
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::projects::model::CreateProjectRequest;
    use crate::domain::projects::repository::SqliteProjectRepository;
    use crate::domain::units::catalog::{self, ProjectPodSpec};
    use crate::domain::units::quadlet::Quadlet;
    use crate::shared::event_emitter::EventEmitter;
    use std::sync::Arc;

    async fn test_state() -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = dir.path().join("fadogen-test.sqlite");
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .expect("connect temp sqlite");
        sqlx::migrate!().run(&pool).await.expect("run migrations");
        let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
        (dir, AppState::new(pool, emitter))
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
            path: tree,
            webroot: tree,
            php_version: "8.4",
            php_config: crate::domain::services::php::model::PhpConfig::default(),
            container_port: 20001,
            enabled,
            octane: true,
            volume_key,
            host_gateway: Some("host.containers.internal"),
            database: None,
            cache: None,
            typesense: false,
            s3_endpoint: None,
            reverb: None,
        };
        std::fs::write(
            reference_dir.join(catalog::project_pod_file_name("alpha")),
            catalog::project_pod(&spec).render(),
        )
        .expect("write pod reference copy");
    }

    #[tokio::test]
    async fn octane_watcher_follows_mode_flag_and_recorded_state() {
        // The watcher runs ONLY with all three conditions met — Container
        // mode, Octane enabled, project switched on — and is stopped by
        // losing any one of them (ADR 0018, issue #51 criteria).
        let (_dir, state) = test_state().await;
        let tree = tempfile::tempdir().expect("project tree");
        let repo = SqliteProjectRepository::new(state.db.clone());
        let project = repo
            .create(
                CreateProjectRequest {
                    name: "alpha".into(),
                    path: tree.path().display().to_string(),
                    watched_directory_id: None,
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
        reconcile_octane_watcher_at(&state, &project.id, DevMode::Container, reference.path())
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

        // A switch to Native stops it.
        reconcile_octane_watcher_at(&state, &project.id, DevMode::Native, reference.path())
            .await
            .expect("reconcile");
        assert!(state.projects.octane_watchers.read().await.is_empty());

        // Recorded OFF: no watcher, even in Container mode.
        write_pod_copy(reference.path(), tree.path(), &volume_key, false);
        reconcile_octane_watcher_at(&state, &project.id, DevMode::Container, reference.path())
            .await
            .expect("reconcile");
        assert!(state.projects.octane_watchers.read().await.is_empty());

        // Recorded ON again but Octane disabled on the row: no watcher.
        write_pod_copy(reference.path(), tree.path(), &volume_key, true);
        repo.set_octane(&project.id, false)
            .await
            .expect("set octane");
        reconcile_octane_watcher_at(&state, &project.id, DevMode::Container, reference.path())
            .await
            .expect("reconcile");
        assert!(state.projects.octane_watchers.read().await.is_empty());
    }

    #[tokio::test]
    async fn a_changed_watch_list_rebuilds_the_running_watcher() {
        // The running callback filters on the entries captured at start: an
        // edited config/octane.php must rebuild the watcher at the next
        // reconciliation, not leave it on the stale list (review of PR #64).
        let (_dir, state) = test_state().await;
        let tree = tempfile::tempdir().expect("project tree");
        let repo = SqliteProjectRepository::new(state.db.clone());
        let project = repo
            .create(
                CreateProjectRequest {
                    name: "alpha".into(),
                    path: tree.path().display().to_string(),
                    watched_directory_id: None,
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

        reconcile_octane_watcher_at(&state, &project.id, DevMode::Container, reference.path())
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
        reconcile_octane_watcher_at(&state, &project.id, DevMode::Container, reference.path())
            .await
            .expect("reconcile");
        let watchers = state.projects.octane_watchers.read().await;
        let handle = watchers.get(&project.id).expect("watcher still running");
        assert_eq!(handle.watch_entries(), ["app", "modules"]);
    }

    #[tokio::test]
    async fn a_watcher_that_cannot_start_surfaces_instead_of_reporting_octane_live() {
        // FSEvents can refuse the watch (a vanished tree, an exhausted
        // handle budget): the reconciliation must return the failure so the
        // gesture surfaces it as a retryable error instead of promising
        // save-triggered reloads with no watcher running (review of
        // PR #64).
        let (_dir, state) = test_state().await;
        let tree = tempfile::tempdir().expect("project tree");
        let repo = SqliteProjectRepository::new(state.db.clone());
        let project = repo
            .create(
                CreateProjectRequest {
                    name: "alpha".into(),
                    path: tree.path().join("gone").display().to_string(),
                    watched_directory_id: None,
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

        let outcome =
            reconcile_octane_watcher_at(&state, &project.id, DevMode::Container, reference.path())
                .await;
        assert!(outcome.is_err(), "a refused watch must surface");
        assert!(state.projects.octane_watchers.read().await.is_empty());
    }

    #[tokio::test]
    async fn bulk_reconciliation_clears_everything_outside_container_mode() {
        let (_dir, state) = test_state().await;
        let tree = tempfile::tempdir().expect("project tree");
        let repo = SqliteProjectRepository::new(state.db.clone());
        let project = repo
            .create(
                CreateProjectRequest {
                    name: "alpha".into(),
                    path: tree.path().display().to_string(),
                    watched_directory_id: None,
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
        reconcile_octane_watcher_at(&state, &project.id, DevMode::Container, reference.path())
            .await
            .expect("reconcile");
        assert!(!state.projects.octane_watchers.read().await.is_empty());

        reconcile_all_octane_watchers_for_mode(&state, DevMode::Native).await;
        assert!(state.projects.octane_watchers.read().await.is_empty());
    }
}
