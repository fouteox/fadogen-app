//! PHP removal. Release the line and mode locks before any pod or Octane restart.

use super::{
    mutation::{Mutation, restore_marker},
    outcome::{Migration, repair_failures},
};
use crate::AppState;
use crate::commands::services::native_octane::{self, FrankenphpNeed};
use crate::domain::projects::{Project, repository::SqliteProjectRepository, versions_file};
use crate::domain::services::{
    error::ServiceError,
    mode::images,
    php::{model::PhpRemoveResult, repository},
};
use crate::error::{AppError, Result};
use crate::shared::{constants::events, events as typed_events};

enum Removal {
    Failed(AppError),
    Removed(PhpRemoveResult),
    Migrated(Migration, Mutation),
}

pub(crate) async fn remove_php_version_on(state: &AppState, version: String) -> Result<()> {
    let (outcome, container_default, moved_servers) = remove_under_lock(state, &version).await?;
    let (mut mutation, reconcile) = match outcome {
        Removal::Failed(failure) => {
            native_octane::restart_projects_native_octane(state, &moved_servers).await;
            return Err(failure);
        }
        Removal::Removed(result) => {
            let reconcile = container_default
                && (result.new_default.is_some() || !result.updated_projects.is_empty());
            publish_updates(
                state,
                result.updated_projects,
                &result.tool_version_file_failures,
            )
            .await;
            (Mutation::default(), reconcile)
        }
        Removal::Migrated(migration, mutation) => (mutation, migration.reconcile_pods),
    };
    if reconcile {
        mutation.reconcile(state).await;
    }
    native_octane::restart_projects_native_octane(state, &moved_servers).await;
    mutation.finish(state).await
}

async fn remove_under_lock(
    state: &AppState,
    version: &str,
) -> Result<(Removal, bool, Vec<String>)> {
    let (_line, _mode_guard) =
        native_octane::lock_line_with_frankenphp(state, FrankenphpNeed::Removal(version)).await?;
    let moved_servers = native_octane::native_octane_on_version(state, version).await?;
    let container_default = state
        .projects
        .service
        .has_container_projects_on_default_php()
        .await?;
    let was_default = repository::get_default_php_version(&state.db).await? == version;
    if container_default
        && was_default
        && let Some(successor) = state.php.service.removal_successor(version).await?
    {
        images::require_frankenphp_image_for_default(&successor)?;
    }
    // Windows refuses to delete a PHP DLL held by a running Octane server.
    // From here every outcome must hand the stopped projects back for restart.
    for id in &moved_servers {
        state.projects.native_octane.stop(id).await;
    }
    let outcome = match state
        .php
        .service
        .remove_version(version, &state.caddy.running)
        .await
    {
        Ok(result) => Removal::Removed(result),
        Err(failure) if was_default => recover(state, version, container_default, failure).await,
        Err(failure) => Removal::Failed(failure.into()),
    };
    Ok((outcome, container_default, moved_servers))
}

async fn recover(
    state: &AppState,
    removed: &str,
    container_default: bool,
    failure: ServiceError,
) -> Removal {
    let current = match repository::get_default_php_version(&state.db).await {
        Ok(current) => current,
        Err(e) => {
            return Removal::Failed(
                ServiceError::InitFailed(format!(
                    "{failure}; the persisted default could not be verified: {e}"
                ))
                .into(),
            );
        }
    };
    let Some(migration) = Migration::detect(removed, current, container_default) else {
        return Removal::Failed(failure.into());
    };
    let repairs = repair_failures(
        restore_marker(&migration.successor),
        reset_pins(state, removed).await,
    );
    Removal::Migrated(migration, Mutation::partial(failure, repairs))
}

async fn reset_pins(state: &AppState, version: &str) -> std::result::Result<(), String> {
    let repo = SqliteProjectRepository::new(state.db.clone());
    let pinned = repo
        .get_native_projects_by_php_version(version)
        .await
        .map_err(|e| format!("projects pinned to the removed version could not be listed: {e}"))?;
    if let Err(e) = repo.reset_native_projects_php_version(version).await {
        let failure: AppError = ServiceError::InitFailed(format!(
            "projects pinned to the removed version could not be reset: {e}"
        ))
        .into();
        for project in pinned {
            state
                .record_project_error_scoped(
                    &project.id,
                    &failure,
                    crate::state::ProjectErrorScope::PhpRepair,
                )
                .await;
        }
        return Err(failure.to_string());
    }
    let ids = pinned.into_iter().map(|p| p.id).collect();
    let (updated, failures) =
        versions_file::sync_tool_versions_for_projects(&state.db, ids, "PHP Remove").await;
    publish_updates(state, updated, &failures).await;
    if let Some((_, detail)) = failures.first() {
        return Err(format!(
            "{} project(s) kept a stale .tool-versions: {detail}",
            failures.len()
        ));
    }
    Ok(())
}

async fn publish_updates(state: &AppState, projects: Vec<Project>, failures: &[(String, String)]) {
    for project in projects {
        state.emitter.emit_serialized(
            events::PROJECT_UPDATED,
            &typed_events::ProjectUpdated { project },
        );
    }
    record_tool_version_file_failures(state, failures).await;
}

/// Records a PhpRepair debt for every project whose `.tool-versions` write
/// failed after its row committed: no pod gesture retries the file, only a
/// successful version change on the project's page, the startup repair
/// resetting it again, or the deletion clears it (review of PR #63).
async fn record_tool_version_file_failures(state: &crate::AppState, failures: &[(String, String)]) {
    for (project_id, detail) in failures {
        let failure: crate::error::AppError =
            crate::domain::services::error::ServiceError::InitFailed(format!(
                "the project's .tool-versions could not be rewritten and still names the \
                 removed PHP version: {detail}"
            ))
            .into();
        state
            .record_project_error_scoped(
                project_id,
                &failure,
                crate::state::ProjectErrorScope::PhpRepair,
            )
            .await;
    }
}

#[cfg(test)]
mod tests;
