use super::*;

/// [`prepare_frankenphp`] for the version a native project runs on.
/// Nothing to do for a project in the Container mode.
async fn prepare_native_octane(state: &AppState, project: &Project) -> ServiceResult<()> {
    if project.mode != DevMode::Native {
        return Ok(());
    }
    prepare_frankenphp(state, &project.php_version).await
}

/// Starts the server of every native project with Octane on, at the
/// launch, then renders each to it. A failure is recorded under its
/// project, whose page and banner show it. The ports of every other project
/// that was given a pair are freed from a server a killed app left behind.
pub(crate) async fn start_all_native_octane(state: &AppState) {
    let projects = match state.projects.service.list_projects().await {
        Ok(projects) => projects,
        Err(e) => {
            log::warn!("[Octane] Projects not listed, no native Octane server started: {e}");
            return;
        }
    };
    // A server an app killed without its shutdown left running for a
    // project deleted before that has no row whose pair frees it: it is
    // stopped here, before any server starts (ADR 0028).
    match paths::bin_dir().and_then(|bin_dir| Ok((bin_dir, paths::native_octane_root()?))) {
        Ok((bin_dir, state_root)) => {
            let known: std::collections::HashSet<String> =
                projects.iter().map(|project| project.id.clone()).collect();
            if let Err(e) = tokio::task::spawn_blocking(move || {
                native_octane::stop_orphan_servers(&bin_dir, &state_root, &known)
            })
            .await
            {
                log::warn!("[Octane] The servers of deleted projects were not looked for: {e}");
            }
        }
        Err(e) => log::warn!("[Octane] Runtimes unlocated, no leftover server looked for: {e}"),
    }
    for listed in projects
        .iter()
        .filter(|project| !wants_native_octane(project) && project.octane_port.is_some())
    {
        let _mode_guard = state.mode_switch_lock.lock().await;
        // The row is read again under the lock: a gesture that turned
        // Octane on since the listing started the server this would stop.
        // A project removed meanwhile had its pair freed by its removal.
        match state.projects.service.get_project(&listed.id).await {
            Ok(project) if !wants_native_octane(&project) => {
                stop_native_octane(state, &project).await;
            }
            Ok(_) => {}
            Err(e) => log::debug!("[Octane] {} not read again: {e}", listed.name),
        }
    }
    // A project listed with Octane on that a gesture turned off or moved
    // into its pod since is stopped by the reconciliation under the lock,
    // which reads its row again. One turned on since runs the server its
    // gesture started.
    for project in projects
        .iter()
        .filter(|project| wants_native_octane(project))
    {
        launch_native_octane(state, project, FailedStart::KeepsOctane).await;
    }
}

/// What [`launch_native_octane`] does with a project whose server does not
/// start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailedStart {
    /// The app's launch: Octane stays on, as the developer set it, and the
    /// project is served by its PHP-FPM until the project page starts its
    /// server again.
    KeepsOctane,
    /// A project created with Octane: Octane turns off, as a failed toggle
    /// leaves it, and the project keeps the PHP-FPM route its registration
    /// rendered.
    TurnsOctaneOff,
}

/// Brings up the server of a native project with Octane on, outside any
/// gesture: at the launch, and once a project created with Octane is
/// registered. Its FrankenPHP is installed before the lock, the server
/// starts under it, then the Proxy local renders the project to its row and
/// the watcher of ADR 0018 follows it. A failure is recorded under the
/// project, and `failed` says what becomes of its Octane.
pub(crate) async fn launch_native_octane(state: &AppState, project: &Project, failed: FailedStart) {
    {
        // A FrankenPHP that cannot be installed is recorded once, without a
        // second attempt under the lock.
        let prepared = prepare_native_octane(state, project).await;
        let _mode_guard = state.mode_switch_lock.lock().await;
        if let Err(failure) = match prepared {
            Ok(()) => reconcile_native_octane(state, &project.id).await,
            Err(failure) => {
                fall_back_to_fpm(state, project).await;
                Err(failure)
            }
        } {
            log::error!(
                "[Octane] The server of {} did not start: {failure}",
                project.name
            );
            let failure = match failed {
                FailedStart::KeepsOctane => failure,
                FailedStart::TurnsOctaneOff => turn_octane_off(state, project, failure).await,
            };
            state
                .record_project_reconciliation_error(&project.id, &failure.into())
                .await;
        }
        // Its first start allocated the ports the Proxy local renders it to.
        if let Err(e) =
            caddy::reconcile_and_reload_project(&state.db, &project.id, state.caddy.running.clone())
                .await
        {
            log::warn!(
                "[Projects] The Proxy local did not follow {}: {e}",
                project.name
            );
        }
        // The watcher of ADR 0018 reloads the server on saves. The rollout
        // that reconciles every watcher runs for the container projects
        // only, and an app without any must not lose the native ones.
        let watched = match &paths::units_reference_dir() {
            Ok(reference_dir) => {
                crate::commands::services::mode::reconcile_octane_watcher_at(
                    state,
                    &project.id,
                    reference_dir,
                )
                .await
            }
            Err(e) => Err(ServiceError::InvalidInput(format!(
                "the unit paths are unavailable: {e}"
            ))),
        };
        if let Err(e) = watched {
            log::warn!(
                "[Octane] No watcher reloads the server of {}: {e}",
                project.name
            );
        }
    }
}

/// Whether the FrankenPHP a project's native server runs on is installed,
/// or the project needs none. A version that cannot be read counts as
/// ready: the start reports it.
pub(crate) async fn frankenphp_ready(state: &AppState, project: &Project) -> bool {
    if !wants_native_octane(project) {
        return true;
    }
    match project_php_version(state, project).await {
        Ok(version) => crate::domain::services::php::frankenphp::is_installed(&version),
        Err(_) => true,
    }
}

/// Starts the server that a switch into the Native mode left for after its
/// lock, its FrankenPHP missing: Octane was turned on after the switch read
/// the flag. The FrankenPHP is installed outside the lock, then the server
/// starts under it, and one that does not start turns Octane off, as a
/// failed switch leaves it (ADR 0028).
pub(crate) async fn start_deferred_native_octane(state: &AppState, project_id: &str) {
    let Ok(project) = state.projects.service.get_project(project_id).await else {
        return;
    };
    if wants_native_octane(&project)
        && state.projects.native_octane.state(project_id) == NativeOctaneState::Stopped
    {
        launch_native_octane(state, &project, FailedStart::TurnsOctaneOff).await;
    }
}

/// Turns Octane off on a project whose server did not start, then stops
/// what the start left: the Proxy local renders the project to its PHP-FPM
/// from the row. Returns the failure to record, with the reason Octane
/// stayed on when the flag could not be saved.
async fn turn_octane_off(
    state: &AppState,
    project: &Project,
    failure: ServiceError,
) -> ServiceError {
    if let Err(e) = state.projects.service.set_octane(&project.id, false).await {
        return ServiceError::InitFailed(format!("{failure}; Octane stayed on: {e}"));
    }
    if let Err(e) = reconcile_native_octane(state, &project.id).await {
        log::warn!(
            "[Octane] What the failed start of {} left was not stopped: {e}",
            project.name
        );
    }
    failure
}
