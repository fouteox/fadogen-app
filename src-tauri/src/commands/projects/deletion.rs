use super::*;

async fn stop_native_project(state: &AppState, project: &Project) {
    state.projects.processes.stop(&project.id, None);
    crate::commands::services::native_octane::stop_native_octane(state, project).await;
}

pub(super) async fn remove_watched_directory(id: String, state: State<'_, AppState>) -> Result<()> {
    // Deletion returns the exact projects it removed; drive both tunnel teardown
    // (deletion only drops DB rows + main Caddyfiles) and the delete events from
    // that single authoritative set, so neither can drift from the other.
    // The watcher is dropped only AFTER the deletion committed: the service
    // can refuse it (a tombstone that cannot be written), and a directory
    // still configured must keep being watched (review of PR #63).
    let deleted_projects = {
        // Under the mode lock, like the single deletion: a native Octane
        // start in flight completes before the rows go (ADR 0028).
        // A copy of a project's data out of its pod ends first: the sweep
        // below would take its member down halfway.
        let mut leaving: Vec<String> = state
            .projects
            .service
            .list_projects()
            .await?
            .into_iter()
            .filter(|project| project.watched_directory_id.as_deref() == Some(id.as_str()))
            .map(|project| project.id)
            .collect();
        leaving.sort_unstable();
        let mut entered = Vec::with_capacity(leaving.len());
        for project_id in &leaving {
            entered.push(state.projects.gates.enter(project_id).await);
        }
        let _mode_guard = state.mode_switch_lock.lock().await;
        // The native Octane servers of the directory's projects stop before
        // their rows go, as in the single deletion: the rows hold the pairs
        // a launch after a crash frees leftover servers from.
        for project in state
            .projects
            .service
            .list_projects()
            .await?
            .iter()
            .filter(|project| project.watched_directory_id.as_deref() == Some(id.as_str()))
        {
            stop_native_project(&state, project).await;
        }
        let deleted_projects = state.projects.service.delete_watched_directory(&id).await?;
        for project in &deleted_projects {
            // Each cascade-deleted project's Octane watcher dies with its
            // row, exactly like the single deletion's: the trees stay on
            // disk, and a surviving handle would keep firing execs at
            // removed containers (review of PR #64). Its native server is
            // stopped again, for a project the directory gained meanwhile.
            state
                .projects
                .octane_watchers
                .write()
                .await
                .remove(&project.id);
            stop_native_project(&state, project).await;
        }
        deleted_projects
    };

    {
        let mut watchers = state.projects.directory_watchers.write().await;
        watchers.remove(&id);
    }

    for project in &deleted_projects {
        crate::commands::services::cloudflared::teardown_project_tunnel(&state, project).await;
        state.emitter.emit_serialized(
            events::PROJECT_DELETED,
            &typed_events::ProjectDeleted {
                project_id: project.id.clone(),
            },
        );
    }

    // In Container mode the deleted projects' Units go now, or their pods
    // would keep running against nothing (see delete_project).
    crate::commands::services::mode::remove_orphan_units_if_machine_running(&state).await?;

    Ok(())
}

pub(super) async fn delete_project(id: String, state: State<'_, AppState>) -> Result<()> {
    // Capture the project before deletion so its tunnel can be torn down after.
    // Only a missing project is benign here: on any other read error, abort rather
    // than delete-then-skip-teardown, which would re-orphan a running tunnel.
    let project = {
        // Under the mode lock: a native Octane start in flight completes
        // before the row goes, and its server is stopped with it (ADR 0028).
        // Past the project's gate first: a copy of its data out of its pod
        // ends before the sweep takes the pod down.
        let _project = state.projects.gates.enter(&id).await;
        let _mode_guard = state.mode_switch_lock.lock().await;
        let project = match state.projects.service.get_project(&id).await {
            Ok(project) => Some(project),
            Err(ProjectError::NotFound(_)) => None,
            Err(e) => return Err(e.into()),
        };
        // Its native Octane server stops before the row goes: the row holds
        // the pair a launch after a crash frees a leftover server from.
        match &project {
            Some(project) => {
                stop_native_project(&state, project).await;
            }
            None => {
                state.projects.processes.stop(&id, None);
                state.projects.native_octane.stop(&id).await
            }
        }
        state.projects.service.delete_project(&id).await?;
        // The deleted project's Octane watcher dies with its row: it must
        // not keep firing execs at the pod the sweep below removes
        // (ADR 0018).
        state.projects.octane_watchers.write().await.remove(&id);
        project
    };
    if let Some(project) = &project {
        crate::commands::services::cloudflared::teardown_project_tunnel(&state, project).await;
    }
    // The deletion IS committed: published before the fallible orphan
    // sweep below, or a caller treating the surfaced sweep failure as a
    // failed mutation would keep the deleted row cached and retry into
    // NotFound (review of PR #63).
    state.emitter.emit_serialized(
        events::PROJECT_DELETED,
        &typed_events::ProjectDeleted {
            project_id: id.clone(),
        },
    );
    // In Container mode the deleted project's Units go now: its pod would
    // keep running, hold its published port and come back at every Machine
    // boot. The row is already gone, so the project reads as orphan, its
    // deletion tombstone, written by the service, keeps even a
    // reference-less remote residue discoverable by the sweep (review of
    // PR #63). A failure surfaces, the deletion itself is done, but the
    // user must know the pod is still up (the next switch or launch
    // retries the removal).
    crate::commands::services::mode::remove_orphan_units_if_machine_running(&state).await?;
    Ok(())
}
