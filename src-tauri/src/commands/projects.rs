//! Tauri commands for project management.

use crate::AppState;
use crate::domain::projects::DevMode;
use crate::domain::projects::error::ProjectError;
use crate::domain::projects::generation::gate::{GenerationRefusal, GenerationTicket};
use crate::domain::projects::generation::prerequisites::{
    PrePipelinePlan, ServiceStatusSnapshot, build_pre_pipeline_plan,
};
use crate::domain::projects::generation::process::{GenerationTooling, SpawningCommands};
use crate::domain::projects::generation::{
    CreateLaravelProjectRequest, CreateSymfonyProjectRequest, LaravelPipeline, SymfonyPipeline,
    emit_generation_progress, resolve_env_service_ports,
};
use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::projects::model::{CreateProjectRequest, Project, WatchedDirectory};
use crate::domain::projects::server::ProjectServer;
use crate::domain::projects::service::{
    on_project_registered, on_projects_registered_batch, reconcile_project_caddyfile,
};
use crate::domain::projects::toolchains::{self, RustAction, RustStatus};
use crate::domain::projects::watcher::start_directory_watcher;
use crate::domain::services::mode::manager::ProjectTarget;
use crate::domain::services::php;
use crate::error::Result;
use crate::shared::constants::events;
use crate::shared::events as typed_events;

use crate::shared::event_emitter::EventEmitter;
use log::warn;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

/// Ends the generation and emits the state event when dropped, so the gate
/// never stays held if the generation future is cancelled or panics mid-run.
/// The ticket is released before the event goes out, so a gesture the event
/// unlocks finds the gate open.
struct GenerationGuard<'a> {
    ticket: Option<GenerationTicket<'a>>,
    emitter: &'a EventEmitter,
}

impl Drop for GenerationGuard<'_> {
    fn drop(&mut self) {
        drop(self.ticket.take());
        self.emitter.emit_serialized(
            events::PROJECT_GENERATION_STATE,
            &typed_events::ProjectGenerationState { generating: false },
        );
    }
}

/// Runs `work` as the one generation, or refuses before running it while
/// another generation or a service change is in progress: a native
/// generation relies on the databases it resolved, from before its pipeline
/// to its last migration.
pub(crate) async fn generate<T>(
    state: &AppState,
    work: impl AsyncFnOnce() -> Result<T>,
) -> Result<T> {
    let ticket = state
        .generation_gate
        .try_begin_generation()
        .map_err(|refusal| match refusal {
            GenerationRefusal::AlreadyGenerating => {
                ProjectError::InvalidInput("A project is already being generated".into())
            }
            GenerationRefusal::ServiceChangeInProgress => ProjectError::ServiceChangeInProgress,
        })?;
    state.emitter.emit_serialized(
        events::PROJECT_GENERATION_STATE,
        &typed_events::ProjectGenerationState { generating: true },
    );
    let _guard = GenerationGuard {
        ticket: Some(ticket),
        emitter: &state.emitter,
    };

    work().await
}

/// Opens a directory picker and watches the selected directory.
#[tauri::command]
#[specta::specta]
pub async fn pick_and_watch_directory(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<WatchedDirectory> {
    // The native folder picker blocks until the user chooses, so run it off the
    // async runtime's worker threads.
    let file_path = tokio::task::spawn_blocking(move || app.dialog().file().blocking_pick_folder())
        .await
        .map_err(|e| ProjectError::WatcherError(format!("Folder picker task failed: {e}")))?
        .ok_or_else(|| ProjectError::WatcherError("No folder selected".into()))?;

    let folder_path = file_path
        .as_path()
        .ok_or_else(|| ProjectError::WatcherError("Cannot convert file path".into()))?;
    let folder_path = folder_path.to_path_buf();
    let path_str = folder_path.display().to_string();

    let watched_dir = state
        .projects
        .service
        .create_watched_directory(&path_str)
        .await?;

    let projects = state
        .projects
        .service
        .scan_directory_for_projects(&watched_dir.id, &folder_path)
        .await?;

    on_projects_registered_batch(
        &state.db,
        &projects,
        state.caddy.running.clone(),
        &state.emitter,
    )
    .await;

    let handle =
        start_directory_watcher(watcher_wiring(&state), folder_path, watched_dir.id.clone())?;
    {
        let mut watchers = state.projects.directory_watchers.write().await;
        watchers.insert(watched_dir.id.clone(), handle);
    }

    Ok(watched_dir)
}

/// Lists all watched directories.
#[tauri::command]
#[specta::specta]
pub async fn list_watched_directories(state: State<'_, AppState>) -> Result<Vec<WatchedDirectory>> {
    Ok(state.projects.service.list_watched_directories().await?)
}

async fn stop_native_project(state: &AppState, project: &Project) {
    state.projects.processes.stop(&project.id, None);
    crate::commands::services::native_octane::stop_native_octane(state, project).await;
}

/// Removes a watched directory and its projects.
#[tauri::command]
#[specta::specta]
pub async fn remove_watched_directory(id: String, state: State<'_, AppState>) -> Result<()> {
    // Deletion returns the exact projects it removed; drive both tunnel teardown
    // (deletion only drops DB rows + main Caddyfiles) and the delete events from
    // that single authoritative set, so neither can drift from the other.
    // The watcher is dropped only AFTER the deletion committed: the service
    // can refuse it (a tombstone that cannot be written), and a directory
    // still configured must keep being watched (review of PR #63).
    let deleted_projects = {
        // Under the mode lock, like the single deletion: a native Octane
        // start in flight completes before the rows go (ADR 0028).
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

/// Lists all projects.
#[tauri::command]
#[specta::specta]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>> {
    Ok(state.projects.service.list_projects().await?)
}

/// Gets a single project by ID.
#[tauri::command]
#[specta::specta]
pub async fn get_project(id: String, state: State<'_, AppState>) -> Result<Project> {
    Ok(state.projects.service.get_project(&id).await?)
}

/// Records that the developer acknowledged the data notice for this
/// project. The dialog opens once per project, before its first passage
/// into the Container mode: it announces the copy the switch performs and
/// the divergence of the two storages afterwards (ADR 0025). Silencing it
/// for every project is a separate settings flag the same dialog offers.
#[tauri::command]
#[specta::specta]
pub async fn acknowledge_project_mode_notice(
    id: String,
    state: State<'_, AppState>,
) -> Result<Project> {
    state.projects.service.acknowledge_mode_notice(&id).await?;
    Ok(state.projects.service.get_project(&id).await?)
}

async fn native_project(state: &AppState, id: &str, server: ProjectServer) -> Result<Project> {
    let project = state.projects.service.get_project(id).await?;
    if project.mode != DevMode::Native || project.server != server {
        return Err(ProjectError::InvalidInput("The project server has changed".into()).into());
    }
    Ok(project)
}

#[tauri::command]
#[specta::specta]
pub async fn prepare_laravel_cli(id: String, state: State<'_, AppState>) -> Result<()> {
    let project = state.projects.service.get_project(&id).await?;
    if project.mode != DevMode::Native
        || !matches!(
            project.server,
            ProjectServer::LaravelRust | ProjectServer::LaravelGo
        )
    {
        return Err(ProjectError::InvalidInput(
            "Expected a native Laravel Rust or Go project".into(),
        )
        .into());
    }
    toolchains::laravel::prepare(true).await?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn prepare_project_go(id: String, state: State<'_, AppState>) -> Result<()> {
    native_project(&state, &id, ProjectServer::LaravelGo).await?;
    toolchains::go::prepare().await?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn prepare_project_rust(
    id: String,
    action: RustAction,
    state: State<'_, AppState>,
) -> Result<RustStatus> {
    let project = native_project(&state, &id, ProjectServer::LaravelRust).await?;
    Ok(toolchains::prepare(project.path.as_ref(), action).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn detect_project_server(id: String, state: State<'_, AppState>) -> Result<Project> {
    let _mode = state.mode_switch_lock.lock().await;
    let previous = state.projects.service.get_project(&id).await?;
    if previous.mode != DevMode::Native {
        return Err(ProjectError::InvalidInput("Expected a native project".into()).into());
    }
    let project = state.projects.service.detect_server(&id).await?;
    if previous.server != project.server {
        state.projects.processes.stop(&id, None);
        super::services::native_octane::follow_project_ports(&state, &id).await;
    }
    Ok(project)
}

/// Sets the project's Octane opt-in (ADR 0014, ADR 0028): the flag is
/// persisted, then a native project's own Octane server starts or stops and
/// the Proxy local follows it, and the recorded pod, if any, in Container
/// mode, is redeposited so its PHP member follows the flag (octane:start or
/// the classic image CMD). The watcher of ADR 0018 is reconciled in both
/// modes. Before any deposit, the pod's flag waits for the next deposit.
#[tauri::command]
#[specta::specta]
pub async fn set_project_octane(
    id: String,
    octane: bool,
    state: State<'_, AppState>,
) -> Result<Project> {
    apply_project_octane(&state, &id, octane).await
}

/// [`set_project_octane`] on the application state.
pub(crate) async fn apply_project_octane(
    state: &AppState,
    id: &str,
    octane: bool,
) -> Result<Project> {
    use crate::domain::services::error::ServiceError;
    use crate::domain::services::mode::manager::ProjectSwitch;
    if octane {
        // Enabling without laravel/octane in the manifest would hand the
        // pod an octane:start that does not exist and restart-loop its PHP
        // member: refused before anything is persisted (review of PR #64).
        // The check reads composer.json best effort; unreadable refuses
        // conservatively. Disabling needs no package.
        let project = state.projects.service.get_project(id).await?;
        if !crate::domain::services::mode::octane::octane_dependency_declared(std::path::Path::new(
            &project.path,
        )) {
            return Err(ServiceError::InvalidInput(format!(
                "project {}: laravel/octane is not in composer.json; install it first \
                 (composer require laravel/octane, then php artisan octane:install)",
                project.name
            ))
            .into());
        }
    }
    // A rendering that failed is reported once the watcher below follows
    // the flag: the server runs, and its saves must reload it all the same.
    let mut render_failure: Option<crate::error::AppError> = None;
    {
        // The flag is saved under the mode lock, and the native server
        // follows it there: a switch of the project either completes first,
        // and the project is native below, or runs after and reads the flag.
        // A native project's FrankenPHP, of the version it runs on under
        // the lock, is installed outside it and before the flag is saved: a
        // slow download queues no gesture, and one that fails leaves Octane
        // off (ADR 0028).
        let _mode_guard = if octane {
            crate::commands::services::native_octane::lock_with_frankenphp(
                state,
                crate::commands::services::native_octane::FrankenphpNeed::Project(id),
            )
            .await?
        } else {
            state.mode_switch_lock.lock().await
        };
        // A native project leaving its Octane server is served by the
        // PHP-FPM of its version again: that FPM runs before the flag is
        // saved, and one that cannot start leaves Octane on, the project on
        // the server that serves it (ADR 0028).
        if !octane {
            let project = state.projects.service.get_project(id).await?;
            if crate::commands::services::native_octane::wants_native_octane(&project) {
                crate::commands::services::native_octane::ensure_fpm(state, &project).await?;
            }
        }
        state.projects.service.set_octane(id, octane).await?;
        // A native project is served by its own Octane server once the flag
        // is on, and by the PHP-FPM of its version again once it is off
        // (ADR 0028): the server starts before the Proxy local and a running
        // tunnel render the project to it, and stops once they render the
        // project to its FPM.
        if state.projects.service.get_project(id).await?.mode == DevMode::Native {
            let started = if octane {
                crate::commands::services::native_octane::reconcile_native_octane(state, id).await
            } else {
                Ok(())
            };
            // A server that did not start leaves the flag off and the
            // project on the PHP-FPM routes it was served by: nothing is
            // rendered to a port nothing serves, and the gesture's error
            // says why. Nothing is left to record under the project.
            if let Err(failure) = started {
                state.projects.service.set_octane(id, false).await?;
                crate::commands::services::native_octane::reconcile_native_octane(state, id)
                    .await?;
                return Err(failure.into());
            }
            // Read again: a first start allocated the ports both render to.
            let project = state.projects.service.get_project(id).await?;
            let proxied =
                reconcile_project_caddyfile(&state.db, id, state.caddy.running.clone()).await;
            let tunneled =
                crate::commands::services::cloudflared::refresh_project_tunnel(state, &project)
                    .await;
            // A server is stopped only once nothing routes to it any more:
            // a failed rendering leaves it serving the old routes.
            if !octane && proxied.is_ok() && tunneled.is_ok() {
                crate::commands::services::native_octane::reconcile_native_octane(state, id)
                    .await?;
            }
            render_failure = proxied
                .map_err(crate::error::AppError::from)
                .and(tunneled)
                .err();
        }
    }
    match crate::commands::services::mode::switch_project_target(
        state,
        id,
        crate::domain::services::mode::manager::ProjectTarget::ContainerRecorded,
    )
    .await
    {
        // The redeposit ran: like the interrupteur, a completed gesture
        // resolves THIS project's pending failure (review of PR #63).
        Ok(ProjectSwitch::Applied) => {
            state.clear_project_reconciliation_error(id).await;
        }
        // Nothing to drive: the flag is saved, the next deposit applies it.
        Ok(ProjectSwitch::NotInContainerMode | ProjectSwitch::NotDeposited) => {}
        // A newer gesture completed meanwhile: the freshest state stands.
        Err(failure @ crate::error::AppError::Service(ServiceError::GestureSuperseded)) => {
            return Err(failure);
        }
        Err(failure) => {
            // The flag IS persisted but the pod still runs the previous
            // command: recorded under the project, like a failed toggle.
            state
                .record_project_reconciliation_error(id, &failure)
                .await;
            return Err(failure);
        }
    }
    if let Some(failure) = render_failure {
        return Err(failure);
    }
    Ok(state.projects.service.get_project(id).await?)
}

/// Validates and persists a project's PHP version, and starts its FPM when
/// the project is native.
///
/// Validation AND persistence run under the mode switch lock: a
/// Native-to-Container transition starting in between could resolve the old
/// version, then let an unsupported one land unvalidated, reported as success
/// while every later bulk resolution fails (review of PR #63). In Container
/// mode a version without a FrankenPHP image cannot run, and a single such
/// project refuses the WHOLE pod resolution: refused before anything is
/// persisted.
///
/// The native line gate is taken alone first, in the order a PHP removal
/// takes it: a gesture making the project native installs or checks the line
/// it read, and a version changed between its plan and its mode write would
/// be committed native with a line nothing installed.
///
/// A project that runs a native Octane server under the locks gets the
/// FrankenPHP of the new version first, installed outside them and before
/// anything is persisted: a version whose FrankenPHP cannot be installed is
/// refused, as its server could not start (ADR 0028).
pub(crate) async fn persist_php_version(
    state: &AppState,
    id: &str,
    project_name: &str,
    version: &str,
) -> Result<Project> {
    let (_line, _mode_guard) = crate::commands::services::native_octane::lock_line_with_frankenphp(
        state,
        crate::commands::services::native_octane::FrankenphpNeed::ProjectVersion { id, version },
    )
    .await?;
    // The project's own mode decides, re-read under the lock: a gesture
    // moving it into the Container mode must not let an unsupported version
    // land unvalidated (review of PR #63).
    let mode = state.projects.service.get_project(id).await?.mode;
    // A native project runs the version on the host: one removed while its
    // FrankenPHP was installed outside the locks is refused here, before
    // anything is persisted (ADR 0028).
    if mode == DevMode::Native
        && version != VERSION_DEFAULT
        && !crate::domain::services::php::manager::is_version_installed(version)
    {
        return Err(
            crate::domain::services::error::ServiceError::VersionNotFound {
                service: crate::domain::services::php::model::DISPLAY_NAME,
                version: version.to_string(),
            }
            .into(),
        );
    }
    if mode == DevMode::Container {
        let concrete = if version == VERSION_DEFAULT {
            crate::domain::services::php::repository::get_default_php_version(&state.db).await?
        } else {
            version.to_string()
        };
        crate::domain::services::mode::images::require_frankenphp_image(project_name, &concrete)?;
    }
    let project = state
        .projects
        .service
        .update_project_php_version(id, version)
        .await?;
    // A native project renders to the PHP-FPM of its version: the FPM must be
    // up before the proxy points at it. Nothing stops, no FPM ever stops for
    // a mode (ADR 0025).
    if mode == DevMode::Native && version != VERSION_DEFAULT {
        php::start_fpm_internal(version, state.php.running_fpm.clone()).await?;
    }
    // A native Octane server runs on the PHP and the FrankenPHP of its
    // version: it starts again on the new one (ADR 0028).
    if crate::commands::services::native_octane::wants_native_octane(&project) {
        crate::commands::services::native_octane::restart_native_octane(state, id).await?;
    }
    Ok(project)
}

/// Updates a project's PHP version.
#[tauri::command]
#[specta::specta]
pub async fn update_project(
    id: String,
    php_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<Project> {
    let mut project = state.projects.service.get_project(&id).await?;
    let previous_php_version = project.php_version.clone();

    if let Some(ref version) = php_version {
        project = persist_php_version(&state, &id, &project.name, version).await?;

        if let Err(e) =
            reconcile_project_caddyfile(&state.db, &id, state.caddy.running.clone()).await
        {
            warn!(
                "[Projects] Failed to update Caddy config for project '{}': {}",
                project.name, e
            );
        }

        // Written before the pod gesture: a reconciliation failure below
        // surfaces as an `Err`, and the persisted version and the tree must
        // already agree by then (review of PR #63).
        if let Err(e) = crate::domain::projects::versions_file::write_tool_versions_file(
            std::path::Path::new(&project.path),
            &project.php_version,
        ) {
            warn!(
                "[Projects] Failed to write .tool-versions file for project '{}': {}",
                project.name, e
            );
        } else {
            // The page's own version change just rewrote both the row and
            // `.tool-versions`: a pending PHP-repair failure for this
            // project is repaired by it (review of PR #63).
            state
                .clear_project_error_scoped(&id, crate::state::ProjectErrorScope::PhpRepair)
                .await;
        }

        // A deposited pod keeps serving the old FrankenPHP image until its
        // Units are redeposited: the update re-runs the gesture with
        // `desired: None`, which follows the state the reference copy
        // records, re-read under the gesture's own lock, so an explicit
        // switch-off overlapping this update can never be resurrected by
        // it (review of PR #63). A switched-on pod is redeposited and
        // restarted, a switched-off one gets fresh copies and stays down,
        // a never-deposited one is left alone. Any failure surfaces: the
        // version IS persisted and a retry of the same update is safe, but
        // the UI must not confirm a runtime change that was not applied
        // (review of PR #63). A version without a FrankenPHP image slipping
        // past the validation through a racing transition additionally
        // rolls the update back, permanent, it would block every later
        // resolution.
        match crate::commands::services::mode::switch_project_target(
            &state,
            &id,
            crate::domain::services::mode::manager::ProjectTarget::ContainerRecorded,
        )
        .await
        {
            Ok(crate::domain::services::mode::manager::ProjectSwitch::Applied) => {
                // This internal reconciliation fully repaired the pod: a
                // pending gesture failure would otherwise keep demanding a
                // retry for work that completed (review of PR #63). The
                // neutral completion event refreshes the cached per-project
                // switch states, the arbitration can have flipped the
                // recorded copy with no pull (hence no event) involved
                // (review of PR #63).
                state.clear_project_reconciliation_error(&id).await;
                state.emitter.emit_serialized(
                    crate::shared::constants::events::MODE_IMAGE_PULL_COMPLETE,
                    &crate::shared::events::ImagePullComplete { batch: 0 },
                );
            }
            // NotDeposited (or a raced Native switch) deposited and started
            // nothing: a pending born-on rollout failure keeps its recovery
            // signal (review of PR #63).
            Ok(_) => {}
            Err(
                failure @ crate::error::AppError::Service(
                    crate::domain::services::error::ServiceError::NoFrankenphpImage { .. },
                ),
            ) => {
                state
                    .projects
                    .service
                    .update_project_php_version(&id, &previous_php_version)
                    .await?;
                if let Err(e) = crate::domain::projects::versions_file::write_tool_versions_file(
                    std::path::Path::new(&project.path),
                    &previous_php_version,
                ) {
                    warn!(
                        "[Projects] Failed to restore .tool-versions for project '{}': {}",
                        project.name, e
                    );
                }
                return Err(failure);
            }
            Err(e) => {
                // The version IS persisted and the frontend's error refetch
                // will display it as current, leaving no same-value retry
                // action on the select: the pending reconciliation is
                // recorded under THIS project, its own successful toggle,
                // internal retry or deletion then clears it, where a
                // global entry would outlive all three (review of PR #63).
                state.record_project_reconciliation_error(&id, &e).await;
                return Err(e);
            }
        }
    }

    Ok(project)
}

/// Deletes a project.
#[tauri::command]
#[specta::specta]
pub async fn delete_project(id: String, state: State<'_, AppState>) -> Result<()> {
    // Capture the project before deletion so its tunnel can be torn down after.
    // Only a missing project is benign here: on any other read error, abort rather
    // than delete-then-skip-teardown, which would re-orphan a running tunnel.
    let project = {
        // Under the mode lock: a native Octane start in flight completes
        // before the row goes, and its server is stopped with it (ADR 0028).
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

/// Checks if a project name is available in the given watched directory.
#[tauri::command]
#[specta::specta]
pub async fn check_project_name_available(
    watched_directory_id: String,
    project_name: String,
    state: State<'_, AppState>,
) -> Result<bool> {
    Ok(state
        .projects
        .service
        .check_project_name_available(&watched_directory_id, &project_name)
        .await?)
}

/// Creates a new Laravel project via composer create-project + full configuration pipeline.
#[tauri::command]
#[specta::specta]
pub async fn create_laravel_project(
    request: CreateLaravelProjectRequest,
    state: State<'_, AppState>,
) -> Result<Project> {
    generate(&state, async || {
        create_laravel_project_inner(&request, &state).await
    })
    .await
}

async fn create_laravel_project_inner(
    request: &CreateLaravelProjectRequest,
    state: &AppState,
) -> Result<Project> {
    // Validate untrusted IPC input before it touches the filesystem or composer args.
    request.validate()?;

    // Resolve watched directory path
    let watched_dirs = state.projects.service.list_watched_directories().await?;
    let watched_dir = watched_dirs
        .iter()
        .find(|d| d.id == request.directory)
        .ok_or_else(|| {
            ProjectError::NotFound(format!(
                "Watched directory not found: {}",
                request.directory
            ))
        })?;
    let parent_dir = std::path::PathBuf::from(&watched_dir.path);

    // Verify name is available
    let available = state
        .projects
        .service
        .check_project_name_available(&request.directory, &request.project_name)
        .await?;
    if !available {
        return Err(ProjectError::AlreadyExists(request.project_name.clone()).into());
    }

    // A project created in Container mode is born switched on and its pod
    // needs a FrankenPHP image for the requested version: refused BEFORE
    // the pipeline runs, instead of a confirmed creation whose pod can
    // never be enabled (review of PR #63). The mode comes from the form and
    // nothing can move it under the pipeline (ADR 0025).
    let creation_mode = request.mode;
    if creation_mode == DevMode::Container {
        crate::domain::services::mode::images::require_frankenphp_image(
            &request.project_name,
            &request.php_version,
        )?;
    }
    // The form opens on the last mode chosen there. A failure only costs
    // the next form its preselection.
    if let Err(e) =
        crate::domain::settings::repository::set_last_project_mode(&state.db, creation_mode).await
    {
        warn!("[Projects] Last creation mode not persisted: {e}");
    }

    // Gather current service status and build the pre-pipeline plan. A
    // Container-mode creation owes the natives no datastore: the pod
    // members provide those (review of PR #63). It owes them its shared
    // services, which are native in either mode and reached on the host
    // gateway (ADR 0025): without this the project's `.env` would name a
    // Reverb, a Typesense or a Garage the machine does not run, and nothing
    // would say so (issue #138). With none selected nothing is gathered,
    // the snapshot refreshes the service metadata over the network.
    let container_creation = creation_mode == DevMode::Container;
    let born_cache = request.born_cache_engine();
    // Where the platform serves no native Typesense or Garage, the pod the
    // birth gesture deposits carries them as members, and that gesture is
    // handed the answer read here, so the two cannot disagree (ADR 0025). The plan must not
    // install what does not exist, nor the pipeline create a bucket in a
    // Garage that will never run natively. Only a Container-mode creation
    // asks, and only about what the form selected.
    use crate::domain::services::singleton::ProjectSingleton;
    let requirements = request.service_requirements();
    let asked = crate::domain::services::mode::native_plan::SharedUse {
        typesense: requirements
            .singletons
            .contains(&ProjectSingleton::Typesense),
        garage: requirements.singletons.contains(&ProjectSingleton::Garage),
    };
    let native_builds = if container_creation && asked.any() {
        crate::commands::services::mode::native_builds_or_served(state, asked).await
    } else {
        crate::domain::services::mode::native_plan::NativeBuilds::all_served()
    };
    let requirements = requirements.carried_by_the_pod(native_builds);
    let plan = if container_creation && requirements.singletons.is_empty() {
        PrePipelinePlan::empty()
    } else {
        build_pre_pipeline_plan(&requirements, &gather_service_status(state).await)
    };

    let pre_pipeline_steps = plan.step_count();
    let pipeline_step_count = LaravelPipeline::step_count(request);
    let total_steps = pre_pipeline_steps + pipeline_step_count;

    // Execute the pre-pipeline plan
    execute_pre_pipeline_plan(&plan, state, total_steps).await?;

    // Resolve service ports AFTER installations (newly installed services are now in DB)
    let mut service_ports = resolve_env_service_ports(
        &state.db,
        request.database.service_type(),
        &request.outdated_datastore_choices,
    )
    .await;
    service_ports.garage_in_pod = container_creation && asked.garage && !native_builds.garage;

    // The database-creation step only acts on a native service observed
    // running at the port the .env will point at, fail-closed: in Container
    // mode the pod bootstraps the database from the .env (ADR 0016).
    let native_database = if container_creation {
        None
    } else {
        resolve_native_database(state, request.database.service_type(), &service_ports).await
    };

    // Resolved after the pre-pipeline plan, which may have just installed
    // what the tooling names, and before the row is reserved, so a refusal
    // here leaves nothing to roll back. The Bun version is the generation's
    // only network read, made here so the pipeline itself stays offline.
    let tooling = resolve_generation_tooling(
        &request.php_version,
        crate::domain::services::vp::service::vp_executable(),
    )?;
    let bun_version = if request.js_package_manager
        == crate::domain::projects::generation::model::JsPackageManager::Bun
    {
        Some(crate::domain::projects::generation::fetch_latest_bun_version().await?)
    } else {
        None
    };

    // Register in DB early to reserve the name and prevent the directory watcher
    // from racing to register the same project during generation. This also
    // resolves the authoritative local_url (sanitized + deduplicated hostname),
    // which the pipeline uses as the project's APP_URL.
    let project_path = parent_dir.join(&request.project_name);
    let project_path_str = project_path.display().to_string();
    let project = state
        .projects
        .service
        .reserve_php_project(CreateProjectRequest {
            name: request.project_name.clone(),
            path: project_path_str,
            watched_directory_id: Some(request.directory.clone()),
            mode: creation_mode,
            // The birth gesture below is the ONLY writer of this flag: it
            // makes the intent durable under the mode switch lock as its
            // first mutation (review of PR #63). Until the gesture runs, a
            // concurrent reconciliation births the row OFF like any watched
            // project; the gesture then deposits ON explicitly and
            // converges.
            container_born_on: false,
            // The Octane feature installs laravel/octane below: the opt-in
            // is recorded at birth so the first deposit already runs
            // octane:start (ADR 0014).
            octane: request.octane,
        })
        .await?;

    // Build the actual pipeline with correct step_offset and the resolved
    // APP_URL. Migrations are skipped only when the selected DATABASE
    // itself is service-backed, SQLite needs no pod member and migrates
    // during generation regardless of a Redis/Valkey queue selection
    // (review of PR #63).
    let skip_service_migrations = container_creation
        && request.database != crate::domain::projects::generation::model::Database::Sqlite;
    let pipeline = LaravelPipeline {
        runner: SpawningCommands,
        tooling,
        request: request.clone(),
        emitter: state.emitter.clone(),
        service_ports,
        step_offset: pre_pipeline_steps,
        app_url: project.local_url.clone(),
        skip_service_migrations,
        native_database,
        bun_version,
    };

    // Run the generation pipeline
    if let Err(e) = pipeline.run(&parent_dir).await {
        rollback_failed_generation(state, &project).await;
        return Err(e.into());
    }

    let project = apply_requested_php_version(state, project, &request.php_version).await?;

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

    // Centralized side effects (FPM ensure + Caddy reconcile + event emission)
    on_project_registered(
        &state.db,
        &project,
        state.php.running_fpm.clone(),
        state.caddy.running.clone(),
        &state.emitter,
    )
    .await;

    // A native project born with Octane is served by its own server from
    // the start, as a launch would serve it (ADR 0028). One that does not
    // start leaves Octane off, as a failed toggle does.
    if crate::commands::services::native_octane::wants_native_octane(&project) {
        crate::commands::services::native_octane::launch_native_octane(
            state,
            &project,
            crate::commands::services::native_octane::FailedStart::TurnsOctaneOff,
        )
        .await;
    }

    if let Some(birth) = ProjectTarget::at_birth(creation_mode, born_cache, native_builds) {
        finalize_birth(state, &project, birth).await;
    }

    Ok(project)
}

/// Creates a new Symfony project via composer create-project + configuration pipeline.
#[tauri::command]
#[specta::specta]
pub async fn create_symfony_project(
    request: CreateSymfonyProjectRequest,
    state: State<'_, AppState>,
) -> Result<Project> {
    generate(&state, async || {
        create_symfony_project_inner(&request, &state).await
    })
    .await
}

async fn create_symfony_project_inner(
    request: &CreateSymfonyProjectRequest,
    state: &AppState,
) -> Result<Project> {
    // Validate untrusted IPC input before it touches the filesystem or composer args.
    request.validate()?;

    // Resolve watched directory path
    let watched_dirs = state.projects.service.list_watched_directories().await?;
    let watched_dir = watched_dirs
        .iter()
        .find(|d| d.id == request.directory)
        .ok_or_else(|| {
            ProjectError::NotFound(format!(
                "Watched directory not found: {}",
                request.directory
            ))
        })?;
    let parent_dir = std::path::PathBuf::from(&watched_dir.path);

    // Verify name is available
    let available = state
        .projects
        .service
        .check_project_name_available(&request.directory, &request.project_name)
        .await?;
    if !available {
        return Err(ProjectError::AlreadyExists(request.project_name.clone()).into());
    }

    // Same pre-pipeline guard as the Laravel creation: a project created in
    // Container mode is born switched on and its pod needs a FrankenPHP
    // image for the requested version, refused BEFORE the pipeline runs.
    // The Symfony request selects no singleton, so no singleton refusal
    // exists.
    let creation_mode = request.mode;
    if creation_mode == DevMode::Container {
        crate::domain::services::mode::images::require_frankenphp_image(
            &request.project_name,
            &request.php_version,
        )?;
    }
    if let Err(e) =
        crate::domain::settings::repository::set_last_project_mode(&state.db, creation_mode).await
    {
        warn!("[Projects] Last creation mode not persisted: {e}");
    }

    // A Container creation owes the natives no datastore: the pod members
    // provide the database (review of PR #63).
    let container_creation = creation_mode == DevMode::Container;
    let plan = if container_creation {
        PrePipelinePlan::empty()
    } else {
        let snapshot = gather_service_status(state).await;
        build_pre_pipeline_plan(&request.service_requirements(), &snapshot)
    };

    let pre_pipeline_steps = plan.step_count();
    let pipeline_step_count = SymfonyPipeline::step_count(request);
    let total_steps = pre_pipeline_steps + pipeline_step_count;

    execute_pre_pipeline_plan(&plan, state, total_steps).await?;

    // Resolve service ports AFTER installations (newly installed services are now in DB)
    let mut service_ports = resolve_env_service_ports(
        &state.db,
        request.database.service_type(),
        &request.outdated_datastore_choices,
    )
    .await;
    if container_creation {
        // The pod member adopts the .env's port, so a native port is kept,
        // but it runs the pinned image, not whatever the native service is:
        // a native serverVersion would make Doctrine target the wrong
        // platform. Cleared, so the URL falls back to the image version.
        service_ports.db_server_version = None;
    }

    // Same fail-closed contract as the Laravel creation: the creation step
    // only acts on a native service observed running at the port the
    // DATABASE_URL will point at (ADR 0016 for Container mode).
    let native_database = if container_creation {
        None
    } else {
        resolve_native_database(state, request.database.service_type(), &service_ports).await
    };

    // Same ordering as the Laravel creation: after the pre-pipeline plan,
    // before the row is reserved. No Symfony step drives vp, so it is not
    // located.
    let tooling = resolve_generation_tooling(&request.php_version, None)?;

    // Register in DB early to reserve the name and prevent the directory
    // watcher from racing to register the same project during generation.
    // This also resolves the authoritative local_url, whose hostname slug
    // names the database.
    let project_path = parent_dir.join(&request.project_name);
    let project_path_str = project_path.display().to_string();
    let project = state
        .projects
        .service
        .reserve_php_project(CreateProjectRequest {
            name: request.project_name.clone(),
            path: project_path_str,
            watched_directory_id: Some(request.directory.clone()),
            mode: creation_mode,
            // Same birth contract as the Laravel creation: the birth
            // gesture below is the flag's only writer (review of PR #63).
            container_born_on: false,
            // Octane is a Laravel feature (ADR 0014).
            octane: false,
        })
        .await?;

    let pipeline = SymfonyPipeline {
        runner: SpawningCommands,
        tooling,
        request: request.clone(),
        emitter: state.emitter.clone(),
        service_ports,
        step_offset: pre_pipeline_steps,
        app_url: project.local_url.clone(),
        native_database,
    };

    // Run the generation pipeline
    if let Err(e) = pipeline.run(&parent_dir).await {
        rollback_failed_generation(state, &project).await;
        return Err(e.into());
    }

    let project = apply_requested_php_version(state, project, &request.php_version).await?;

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

    // Centralized side effects (FPM ensure + Caddy reconcile + event emission)
    on_project_registered(
        &state.db,
        &project,
        state.php.running_fpm.clone(),
        state.caddy.running.clone(),
        &state.emitter,
    )
    .await;

    // A Symfony creation offers no cache choice: the resolution decides
    // the engine on its own.
    if let Some(birth) = ProjectTarget::at_birth(
        creation_mode,
        None,
        // A Symfony creation selects no Typesense nor Garage.
        crate::domain::services::mode::native_plan::NativeBuilds::all_served(),
    ) {
        finalize_birth(state, &project, birth).await;
    }

    Ok(project)
}

/// Rolls back the provisional row after a failed pipeline.
///
/// A concurrent Container reconciliation can have deposited and started the
/// still-generating project, the row and its born-on intent land before
/// the pipeline. The orphan sweep builds its living set from the rows: it
/// only makes those Units orphans once the row is VERIFIABLY gone, so the
/// sweep runs after a successful deletion only; a sweep failure lands in
/// the cleanup slot like every deletion-driven sweep (review of PR #63).
async fn rollback_failed_generation(state: &AppState, project: &Project) {
    match state.projects.service.delete_project(&project.id).await {
        Ok(()) => {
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

/// Sets the project-specific PHP version if not default. Revalidated under
/// the mode switch lock: the pre-pipeline check ran before the LONG
/// generation, and a switch to Container completing meanwhile would let
/// an unsupported version persist here, poisoning every later bulk
/// resolution. The creation stays committed on the default version the
/// row was registered (and possibly already deposited) with; the
/// permanent failure lands in the dashboard's slot (review of PR #63).
async fn apply_requested_php_version(
    state: &AppState,
    project: Project,
    requested_php_version: &str,
) -> Result<Project> {
    use crate::domain::services::php::repository as php_repo;

    let default_php = php_repo::get_default_php_version(&state.db).await.ok();
    if default_php.as_deref() == Some(requested_php_version) {
        return Ok(project);
    }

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
            .update_project_php_version(&project.id, requested_php_version)
            .await?),
        Err(e) => {
            let failure: crate::error::AppError = e.into();
            warn!(
                "[Projects] Project '{}' keeps the default PHP version: {}",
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
async fn finalize_birth(state: &AppState, project: &Project, birth: ProjectTarget) {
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

/// Resolves the tooling a generation drives from the app paths, for the PHP
/// version of the request: the command resolves, the domain receives.
fn resolve_generation_tooling(
    php_version: &str,
    vp: Option<std::path::PathBuf>,
) -> Result<GenerationTooling> {
    use crate::infra::paths;

    Ok(GenerationTooling {
        php_cli: paths::php_binary_path(php_version, "cli")?,
        php_config_dir: paths::php_config_dir(php_version)?,
        composer_phar: paths::composer_phar_path()?,
        vp,
        server_cert: paths::server_cert_path()?,
        server_key: paths::server_key_path()?,
    })
}

/// The watcher's wiring, drawn from the live application state.
pub(crate) fn watcher_wiring(state: &AppState) -> crate::domain::projects::watcher::WatcherWiring {
    crate::domain::projects::watcher::WatcherWiring {
        emitter: state.emitter.clone(),
        service: state.projects.service.clone(),
        pool: state.db.clone(),
        running_fpm: state.php.running_fpm.clone(),
        caddy_running: state.caddy.running.clone(),
        deleted_cleanup: crate::commands::services::mode::deleted_project_cleanup(state),
        project_errors: state.project_reconciliation_errors.clone(),
    }
}

/// Resolves the database-creation target: the running datastore matching the
/// engine and port the project's `.env` will point at, with the managed
/// binary directory its client lives in. `None` (service not observed
/// running, port drift, SQLite) keeps the pipeline's creation step inert
/// rather than acting on an unobserved state.
async fn resolve_native_database(
    state: &AppState,
    database: Option<crate::domain::services::datastore::model::ServiceType>,
    service_ports: &crate::domain::projects::generation::pipeline::EnvServicePorts,
) -> Option<crate::domain::projects::generation::NativeDatabase> {
    use crate::domain::projects::generation::{NativeDatabase, matching_running_database};

    let running: Vec<_> = {
        let running = state.datastore.running_services.read().await;
        running
            .values()
            .map(|s| (s.service_type, s.major.clone(), s.port))
            .collect()
    };
    matching_running_database(database, &running, service_ports.db_port).and_then(
        |(service_type, major, port)| {
            crate::infra::paths::service_binary_dir(service_type.as_str(), &major)
                .ok()
                .map(|binary_dir| NativeDatabase {
                    service_type,
                    binary_dir,
                    port,
                })
        },
    )
}

/// Gathers current service status snapshot for the pre-pipeline plan.
async fn gather_service_status(state: &AppState) -> ServiceStatusSnapshot {
    use crate::domain::services::datastore::repository as datastore_repo;
    use crate::domain::services::singleton::{self, ProjectSingleton};

    let installed_datastores = datastore_repo::get_all_services(&state.db)
        .await
        .unwrap_or_default();

    let metadata = state.datastore.service.refresh_metadata().await.ok();
    let available_datastores = match metadata {
        Some(ref m) => state
            .datastore
            .service
            .get_available_services(m)
            .await
            .unwrap_or_default(),
        None => Vec::new(),
    };

    let running_datastore_ids = {
        let running = state.datastore.running_services.read().await;
        running.keys().cloned().collect()
    };

    use crate::commands::services::garage::GarageOps;
    use crate::commands::services::reverb::ReverbOps;
    use crate::commands::services::typesense::TypesenseOps;

    let reverb_status = singleton::get_status(&ReverbOps, &state.db, &state.reverb)
        .await
        .map(|s| s.status)
        .unwrap_or(singleton::ServiceRunStatus::NotInstalled);
    let typesense_status = singleton::get_status(&TypesenseOps, &state.db, &state.typesense)
        .await
        .map(|s| s.status)
        .unwrap_or(singleton::ServiceRunStatus::NotInstalled);
    let garage_status = singleton::get_status(&GarageOps, &state.db, &state.garage)
        .await
        .map(|s| s.status)
        .unwrap_or(singleton::ServiceRunStatus::NotInstalled);

    ServiceStatusSnapshot {
        installed_datastores,
        available_datastores,
        running_datastore_ids,
        singleton_statuses: vec![
            (ProjectSingleton::Reverb, reverb_status),
            (ProjectSingleton::Typesense, typesense_status),
            (ProjectSingleton::Garage, garage_status),
        ],
    }
}

/// Executes the pre-pipeline actions (installs and starts).
async fn execute_pre_pipeline_plan(
    plan: &PrePipelinePlan,
    state: &AppState,
    total_steps: u32,
) -> Result<()> {
    use crate::commands::services::singleton_dispatch;
    use crate::domain::services::datastore::ports;

    let mut current_step: u32 = 0;

    for install in &plan.datastore_installs {
        current_step += 1;
        emit_generation_progress(
            &state.emitter,
            "installingService",
            current_step,
            total_steps,
        );
        let port = ports::suggest_port(&state.db, install.service_type)
            .await
            .map_err(|e| ProjectError::GenerationFailed {
                step: "installingService".into(),
                detail: e.to_string(),
            })?;
        state
            .datastore
            .service
            .install_service(
                &state.emitter,
                install.service_type,
                &install.major,
                port,
                true,
            )
            .await
            .map_err(|e| ProjectError::GenerationFailed {
                step: "installingService".into(),
                detail: e.to_string(),
            })?;
    }

    for &singleton in &plan.singleton_installs {
        current_step += 1;
        emit_generation_progress(
            &state.emitter,
            "installingService",
            current_step,
            total_steps,
        );
        singleton_dispatch::install_singleton(singleton, state)
            .await
            .map_err(|e| ProjectError::GenerationFailed {
                step: "installingService".into(),
                detail: e.to_string(),
            })?;
    }

    if plan.has_starts() {
        current_step += 1;
        emit_generation_progress(
            &state.emitter,
            "startingServices",
            current_step,
            total_steps,
        );

        for service_id in &plan.datastore_starts {
            if let Err(e) = state
                .datastore
                .service
                .start_service(&state.emitter, service_id)
                .await
            {
                warn!("[Projects] Failed to start datastore {}: {}", service_id, e);
            }
        }

        for &singleton in &plan.singleton_starts {
            if let Err(e) = singleton_dispatch::start_singleton(singleton, state).await {
                warn!("[Projects] Failed to start singleton {}: {}", singleton, e);
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::projects::generation::gate::GenerationGate;

    #[test]
    fn the_guard_opens_the_gate_before_announcing_the_end() {
        let gate = std::sync::Arc::new(GenerationGate::default());
        let open_when_announced = std::sync::Arc::new(parking_lot::Mutex::new(None));
        let emitter: EventEmitter = {
            let gate = gate.clone();
            let open_when_announced = open_when_announced.clone();
            std::sync::Arc::new(move |_: &str, _: serde_json::Value| {
                *open_when_announced.lock() = Some(gate.try_begin_service_change().is_ok());
            })
        };
        {
            let _guard = GenerationGuard {
                ticket: Some(gate.try_begin_generation().expect("start a generation")),
                emitter: &emitter,
            };
            assert!(
                gate.try_begin_service_change().is_err(),
                "the gate is held during the generation"
            );
        }
        assert_eq!(
            *open_when_announced.lock(),
            Some(true),
            "the end must be announced once the gate is open again"
        );
    }
}
