use super::*;

/// Starts again the server of every native project that runs on `version`,
/// its own or the default one, once that PHP's runtime or configuration
/// changed: a running server keeps what it loaded until its next start
/// (ADR 0028). Takes the mode switch lock for each project, with the
/// FrankenPHP of its version installed outside it, and reads the project's
/// version again under it. A failure is recorded under its project, and the
/// next one goes on.
pub(crate) async fn restart_version_native_octane(state: &AppState, version: &str) {
    let projects = match state.projects.service.list_projects().await {
        Ok(projects) => projects,
        Err(e) => {
            log::warn!("[Octane] Projects not listed, no native Octane server restarted: {e}");
            return;
        }
    };
    let short = paths::version_short(version);
    for project in projects
        .iter()
        .filter(|project| wants_native_octane(project))
    {
        // A project on another version needs nothing installed for it.
        if !project_php_version(state, project)
            .await
            .is_ok_and(|runs_on| paths::version_short(&runs_on) == short)
        {
            continue;
        }

        restart_candidates(state, std::slice::from_ref(&project.id), Some(version)).await;
    }
}

/// The native projects whose Octane server runs on `version`, their own or
/// the default one.
pub(crate) async fn native_octane_on_version(
    state: &AppState,
    version: &str,
) -> Result<Vec<String>> {
    let short = paths::version_short(version);
    let mut ids = Vec::new();
    for project in state.projects.service.list_projects().await? {
        if wants_native_octane(&project)
            && paths::version_short(&project_php_version(state, &project).await?) == short
        {
            ids.push(project.id);
        }
    }
    Ok(ids)
}

/// Starts again the servers of `project_ids` on their current rows, each
/// under the mode switch lock with the FrankenPHP of its version installed
/// outside it: the projects a removed PHP version moved to another one. A
/// failure is recorded under its project, and the next one goes on.
pub(crate) async fn restart_projects_native_octane(state: &AppState, project_ids: &[String]) {
    restart_candidates(state, project_ids, None).await
}

pub(super) async fn restart_candidates(
    state: &AppState,
    project_ids: &[String],
    version: Option<&str>,
) {
    for project_id in project_ids {
        if let Err(failure) = restart_candidate(state, project_id, version).await {
            log::error!("[Octane] The server of {project_id} did not start again: {failure}");
            state
                .record_project_reconciliation_error(project_id, &failure)
                .await;
        }
    }
}

async fn restart_candidate(
    state: &AppState,
    project_id: &str,
    version: Option<&str>,
) -> Result<()> {
    let need = match version {
        Some(version) => FrankenphpNeed::UpdatedLine {
            id: project_id,
            version,
        },
        None => FrankenphpNeed::Server(project_id),
    };
    let _mode_guard = lock_with_frankenphp(state, need).await?;
    if let Some(version) = version {
        // The project may have switched PHP lines while the install ran outside the lock.
        let current = state.projects.service.get_project(project_id).await?;
        if !wants_native_octane(&current)
            || paths::version_short(&project_php_version(state, &current).await?)
                != paths::version_short(version)
        {
            return Ok(());
        }
    }
    restart_native_octane(state, project_id)
        .await
        .map_err(Into::into)
}

/// Starts again the server of every native project on the default PHP
/// version, once that default changed: a server runs on the PHP and the
/// FrankenPHP of its version. Run under the mode switch lock the caller
/// holds. A failure is recorded under its project, and the next one goes on.
pub(crate) async fn restart_default_version_native_octane(state: &AppState) {
    let projects = match state.projects.service.list_projects().await {
        Ok(projects) => projects,
        Err(e) => {
            log::warn!("[Octane] Projects not listed, no native Octane server restarted: {e}");
            return;
        }
    };
    for project in projects
        .iter()
        .filter(|project| project.php_version == VERSION_DEFAULT && wants_native_octane(project))
    {
        if let Err(failure) = restart_native_octane(state, &project.id).await {
            log::error!(
                "[Octane] The server of {} did not start on the new default PHP: {failure}",
                project.name
            );
            state
                .record_project_reconciliation_error(&project.id, &failure.into())
                .await;
        }
    }
}
