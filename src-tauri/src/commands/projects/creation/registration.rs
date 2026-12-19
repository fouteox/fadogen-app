use super::*;

pub(super) async fn finish_generation(
    state: &AppState,
    project: Project,
    version: &str,
    outcome: crate::domain::projects::error::Result<PathBuf>,
) -> Result<Project> {
    if let Err(e) = outcome {
        rollback_failed_generation(state, &project).await;
        return Err(e.into());
    }

    let project = apply_requested_php_version(state, project, version).await?;

    // Write .tool-versions (version management, not part of registration)
    if let Err(e) = crate::domain::projects::versions_file::write_tool_versions_file(
        std::path::Path::new(&project.path),
        &project.php_version,
    ) {
        warn!(
            "[Projects] Failed to write .tool-versions for '{}': {}",
            project.name, e
        );
    }

    publish_project(state, &project).await;
    Ok(project)
}

pub(super) async fn publish_project(state: &AppState, project: &Project) {
    // Centralized side effects (FPM ensure + Caddy reconcile + event emission)
    on_project_registered(
        &state.db,
        project,
        state.php.running_fpm.clone(),
        state.caddy.running.clone(),
        &state.emitter,
    )
    .await;
}

/// Rolls back the provisional row after a failed pipeline.
///
/// A concurrent Container reconciliation can have deposited and started the
/// still-generating project, the row and its born-on intent land before
/// the pipeline. The orphan sweep builds its living set from the rows: it
/// only makes those Units orphans once the row is VERIFIABLY gone, so the
/// sweep runs after a successful deletion only; a sweep failure lands in
/// the cleanup slot like every deletion-driven sweep (review of PR #63).
pub(super) async fn rollback_failed_generation(state: &AppState, project: &Project) {
    match state.projects.service.delete_project(&project.id).await {
        Ok(()) => {
            // The files of the generation reached the pages that list the
            // projects, the watcher reading them as they arrived.
            state.emitter.emit_serialized(
                crate::shared::constants::events::PROJECT_DELETED,
                &crate::shared::events::ProjectDeleted {
                    project_id: project.id.clone(),
                },
            );
            if let Err(cleanup) =
                crate::commands::services::mode::remove_orphan_units_if_machine_running(state).await
            {
                warn!("[Projects] Rolled-back project's Units not removed: {cleanup}");
            }
        }
        Err(delete_err) => {
            // The provisional row survives, PUBLISHED, or the cached
            // project list would not show the row the user must delete
            // while an immediate retry hits AlreadyExists: no created
            // event ever fired, the pipeline having failed before it
            // (review of PR #63). Its born-on flag needs NO reset: the
            // row was created with the flag false and only a gesture
            // raises it, resetting here could race a concurrent ON
            // gesture on the just-published row, advancing the
            // revision under it and reading later as an explicit OFF
            // (review of PR #63).
            warn!(
                "[Projects] Rolled-back project's row not deleted: {}",
                delete_err
            );
            state.emitter.emit_serialized(
                crate::shared::constants::events::PROJECT_CREATED,
                &crate::shared::events::ProjectCreated {
                    project: project.clone(),
                },
            );
        }
    }
}

/// Replacing a project can retain a pin even when the new selection is the default.
pub(super) fn version_change<'a>(
    current: &str,
    requested: &'a str,
    default: Option<&str>,
) -> Option<&'a str> {
    let selected = if default == Some(requested) {
        VERSION_DEFAULT
    } else {
        requested
    };
    (selected != current).then_some(selected)
}

/// Sets the project-specific PHP version, including a reset to the default. Revalidated under
/// the mode switch lock: the pre-pipeline check ran before the LONG
/// generation, and a switch to Container completing meanwhile would let
/// an unsupported version persist here, poisoning every later bulk
/// resolution. The creation stays committed on the previous version if
/// the selected version cannot be applied; the
/// permanent failure lands in the dashboard's slot (review of PR #63).
async fn apply_requested_php_version(
    state: &AppState,
    project: Project,
    requested_php_version: &str,
) -> Result<Project> {
    use crate::domain::services::php::repository as php_repo;

    let default_php = php_repo::get_default_php_version(&state.db).await.ok();
    let Some(selection) = version_change(
        &project.php_version,
        requested_php_version,
        default_php.as_deref(),
    ) else {
        return Ok(project);
    };

    // Validation AND persistence under one lock acquisition: dropping
    // the guard in between would let a Container switch complete while
    // the update awaits, landing the unsupported row after all (review
    // of PR #63). The creation is COMMITTED by now: even an unreadable
    // mode must not fail the command, the requested version is simply
    // not persisted (unvalidated), the failure lands under the project
    // and the page's version selector retries (review of PR #63).
    let _mode_guard = state.mode_switch_lock.lock().await;
    let validated = match state.projects.service.get_project(&project.id).await {
        Ok(fresh) if fresh.mode == DevMode::Container => {
            crate::domain::services::mode::images::require_frankenphp_image(
                &project.name,
                requested_php_version,
            )
        }
        Ok(_) => Ok(()),
        Err(e) => Err(crate::domain::services::error::ServiceError::InitFailed(
            format!("the project mode could not be read to validate the PHP version: {e}"),
        )),
    };
    match validated {
        Ok(()) => Ok(state
            .projects
            .service
            .update_project_php_version(&project.id, selection)
            .await?),
        Err(e) => {
            let failure: crate::error::AppError = e.into();
            warn!(
                "[Projects] Project '{}' keeps its previous PHP version: {}",
                project.name, failure
            );
            // PhpRepair-scoped: the requested version was NOT applied,
            // and no pod toggle ever applies it, only a successful
            // version change on the project's page (or its deletion)
            // clears this, where a PodReconciliation entry would be
            // cleared by the first successful toggle with the project
            // silently left on the default (review of PR #63).
            state
                .record_project_error_scoped(
                    &project.id,
                    &failure,
                    crate::state::ProjectErrorScope::PhpRepair,
                )
                .await;
            Ok(project)
        }
    }
}

/// Runs the birth gesture of a project created through Fadogen in Container
/// mode: it is born switched on and deposits its Units at creation
/// (ADR 0017). Best-effort, the project itself is created either way, and
/// the switch on its page retries.
///
/// No mode-crossing debt can arise any more: the mode is a property of the
/// row chosen by the creation itself, so nothing can move it under a
/// running pipeline (ADR 0025).
/// `born_cache` is the cache engine the creation form chose, which nothing
/// else can tell the first deposit: the `.env` only ever says `redis`, and a
/// newborn project has neither a native instance nor a deposited member
/// (ADR 0025).
pub(super) async fn finalize_birth(state: &AppState, project: &Project, birth: ProjectTarget) {
    match crate::commands::services::mode::switch_project_target(state, &project.id, birth).await {
        Ok(_) => {}
        // Superseded: the user switched the project OFF while its birth
        // gesture was pulling, the freshest state stands, nothing pending
        // (review of PR #63).
        Err(crate::error::AppError::Service(
            crate::domain::services::error::ServiceError::GestureSuperseded,
        )) => {
            warn!(
                "[Projects] Project '{}' birth gesture superseded by a newer gesture",
                project.name
            );
        }
        // The creation itself committed, row, generated tree,
        // registration, so it is reported as the success it is (an Err
        // here would strand the frontend on a project it refuses to
        // navigate to, and a retry on AlreadyExists). But the failure must
        // not vanish into a log line: the deposited copy can already record
        // ON while the pod is down, and this path has no caller-visible
        // error, every born-on rollout failure lands in the dashboard's
        // reconciliation slot, where the next launch or the page's own
        // switch retries it (review of PR #63).
        Err(failure) => {
            warn!(
                "[Projects] Project '{}' is born switched on but its pod rollout failed: {}",
                project.name, failure
            );
            state
                .record_project_reconciliation_error(&project.id, &failure)
                .await;
        }
    }
}
