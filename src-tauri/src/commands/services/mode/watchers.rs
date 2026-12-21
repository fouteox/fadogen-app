use super::*;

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
    if project.server.is_compiled() || !project.octane {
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
pub(super) async fn reconcile_all_octane_watchers_at(
    state: &AppState,
    reference_dir: &std::path::Path,
) {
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
