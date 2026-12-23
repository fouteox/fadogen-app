use crate::{AppState, error::Result};

/// Re-runs the pod gesture (`desired: None`) for every project on the
/// default PHP version: a deposited default-version pod keeps serving its
/// old image until redeposited. The first failure is persisted in the
/// dashboard's reconciliation slot before surfacing, the mutation that
/// changed the default is already committed and the frontend hides any
/// same-value retry action, so the same-mode retry is the recovery path
/// (review of PR #63).
pub(super) async fn reconcile_default_version_projects(state: &AppState) -> Result<()> {
    // The default change or removal is already committed: even the
    // enumeration failing must land in the slot, or the dashboard would
    // have no same-mode retry for pods left on the old image (review of
    // PR #63).
    let projects = match state.projects.service.list_projects().await {
        Ok(projects) => projects,
        Err(e) => {
            let failure: crate::error::AppError = e.into();
            state.record_startup_reconciliation_error(&failure).await;
            return Err(failure);
        }
    };
    let mut first_failure: Option<crate::error::AppError> = None;
    let mut any_applied = false;
    for project in projects {
        if project.server.is_compiled()
            || project.php_version != crate::domain::projects::model::VERSION_DEFAULT
        {
            continue;
        }
        match crate::commands::services::mode::switch_project_target(
            state,
            &project.id,
            crate::domain::services::mode::manager::ProjectTarget::ContainerRecorded,
        )
        .await
        {
            Ok(crate::domain::services::mode::manager::ProjectSwitch::Applied) => {
                // Repaired: a pending gesture failure of this project is
                // resolved by the completed reconciliation (review of
                // PR #63).
                state.clear_project_reconciliation_error(&project.id).await;
                any_applied = true;
            }
            // NotDeposited (or a raced Native switch) deposited and started
            // nothing: a pending recovery signal survives (review of
            // PR #63).
            Ok(_) => {}
            Err(e) => {
                // A row deleted between the enumeration and the gesture is
                // a completed skip, like the watcher catch-up treats it:
                // nothing is pending for a project that no longer exists
                // (review of PR #63).
                if matches!(
                    state.projects.service.get_project(&project.id).await,
                    Err(crate::domain::projects::error::ProjectError::NotFound(_))
                ) {
                    continue;
                }
                log::error!(
                    "[PHP] Pod of '{}' not reconciled after the default change: {}",
                    project.name,
                    e
                );
                // Recorded under the affected project, like every other
                // per-project rollout failure: its own toggle, internal
                // retry or deletion clears it, the global slot is
                // reserved for the enumeration failure above (review of
                // PR #63).
                state
                    .record_project_reconciliation_error(&project.id, &e)
                    .await;
                first_failure.get_or_insert(e);
            }
        }
    }
    // One neutral completion event for the whole loop: an arbitration can
    // have flipped recorded copies with no pull involved, and the cached
    // per-project switch states must refetch, a FAILED gesture can have
    // deposited the new state before its service or proxy step broke, so
    // failures refresh too (review of PR #63).
    if any_applied || first_failure.is_some() {
        state.emitter.emit_serialized(
            crate::shared::constants::events::MODE_IMAGE_PULL_COMPLETE,
            &crate::shared::events::ImagePullComplete { batch: 0 },
        );
    }
    if let Some(failure) = first_failure {
        return Err(failure);
    }
    Ok(())
}
