use super::*;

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
