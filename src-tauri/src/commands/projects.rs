//! Tauri commands for project management.

use crate::AppState;
use crate::domain::projects::error::ProjectError;
use crate::domain::projects::generation::prerequisites::{
    PrePipelinePlan, ServiceStatusSnapshot, build_pre_pipeline_plan, required_datastore_types,
    required_singletons,
};
use crate::domain::projects::generation::{
    CreateLaravelProjectRequest, CreateSymfonyProjectRequest, LaravelPipeline, SymfonyPipeline,
    emit_generation_progress, resolve_env_service_ports,
};
use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::projects::model::{CreateProjectRequest, Project, WatchedDirectory};
use crate::domain::projects::service::{
    on_project_registered, on_projects_registered_batch, reconcile_caddy_if_native,
};
use crate::domain::projects::watcher::start_directory_watcher;
use crate::domain::services::php;
use crate::domain::settings::{model::DevMode, repository::get_dev_mode};
use crate::error::Result;
use crate::shared::constants::events;
use crate::shared::events as typed_events;

use crate::shared::event_emitter::EventEmitter;
use log::warn;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

/// Resets `generating_project` (and emits the state event) when dropped, so the
/// flag never stays stuck `true` if the generation future is cancelled or panics
/// mid-run.
struct GenerationGuard<'a> {
    flag: &'a AtomicBool,
    emitter: &'a EventEmitter,
}

impl Drop for GenerationGuard<'_> {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
        self.emitter.emit_serialized(
            events::PROJECT_GENERATION_STATE,
            &typed_events::ProjectGenerationState { generating: false },
        );
    }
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
    let deleted_projects = state.projects.service.delete_watched_directory(&id).await?;

    {
        let mut watchers = state.projects.directory_watchers.write().await;
        watchers.remove(&id);
    }

    for project in &deleted_projects {
        // Each cascade-deleted project's Octane watcher dies with its row,
        // exactly like the single deletion's: the trees stay on disk, and a
        // surviving handle would keep firing execs at removed containers
        // (review of PR #64).
        state
            .projects
            .octane_watchers
            .write()
            .await
            .remove(&project.id);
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
    crate::commands::services::mode::remove_orphan_units_if_container(&state).await?;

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

/// Sets the project's Octane opt-in (ADR 0014): the flag is persisted,
/// then the recorded pod — if any, in Container mode — is redeposited so
/// its PHP member follows the flag (octane:start or the classic image
/// CMD), and the native watcher is reconciled (ADR 0018). Outside
/// Container mode, or before any deposit, the flag simply waits for the
/// next deposit.
#[tauri::command]
#[specta::specta]
pub async fn set_project_octane(
    id: String,
    octane: bool,
    state: State<'_, AppState>,
) -> Result<Project> {
    use crate::domain::services::error::ServiceError;
    use crate::domain::services::mode::manager::ProjectSwitch;
    if octane {
        // Enabling without laravel/octane in the manifest would hand the
        // pod an octane:start that does not exist and restart-loop its PHP
        // member: refused before anything is persisted (review of PR #64).
        // The check reads composer.json best effort; unreadable refuses
        // conservatively. Disabling needs no package.
        let project = state.projects.service.get_project(&id).await?;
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
    state.projects.service.set_octane(&id, octane).await?;
    match crate::commands::services::mode::switch_project_container_state(&state, &id, None).await {
        // The redeposit ran: like the interrupteur, a completed gesture
        // resolves THIS project's pending failure (review of PR #63).
        Ok(ProjectSwitch::Applied) => {
            state.clear_project_reconciliation_error(&id).await;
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
                .record_project_reconciliation_error(&id, &failure)
                .await;
            return Err(failure);
        }
    }
    Ok(state.projects.service.get_project(&id).await?)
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
        // Validation AND persistence run under the mode switch lock: a
        // Native-to-Container transition starting in between could resolve
        // the old version, then let an unsupported one land unvalidated —
        // reported as success while every later bulk resolution fails
        // (review of PR #63). In Container mode a version without a
        // FrankenPHP image cannot run, and a single such project refuses
        // the WHOLE pod resolution: refused before anything is persisted.
        {
            let _mode_guard = state.mode_switch_lock.lock().await;
            // An unreadable mode must not default to Native: the Container
            // guard would be skipped and the unsupported version persisted
            // (review of PR #63).
            let mode = get_dev_mode(&state.db).await?;
            if mode == DevMode::Container {
                let concrete = if version == VERSION_DEFAULT {
                    crate::domain::services::php::repository::get_default_php_version(&state.db)
                        .await?
                } else {
                    version.clone()
                };
                crate::domain::services::mode::images::require_frankenphp_image(
                    &project.name,
                    &concrete,
                )?;
            }
            project = state
                .projects
                .service
                .update_project_php_version(&id, version)
                .await?;
            // Started under the same acquisition as the mode decision: a
            // Container switch queued on the lock stops every native
            // service the moment it runs, and an FPM started after it from
            // this stale read would sit beside the container stack (review
            // of PR #63).
            if mode == DevMode::Native && version != VERSION_DEFAULT {
                php::start_fpm_internal(version, state.php.running_fpm.clone()).await?;
            }
        }

        if let Err(e) = reconcile_caddy_if_native(&state.db, &id, state.caddy.running.clone()).await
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
        // records — re-read under the gesture's own lock, so an explicit
        // switch-off overlapping this update can never be resurrected by
        // it (review of PR #63). A switched-on pod is redeposited and
        // restarted, a switched-off one gets fresh copies and stays down,
        // a never-deposited one is left alone. Any failure surfaces: the
        // version IS persisted and a retry of the same update is safe, but
        // the UI must not confirm a runtime change that was not applied
        // (review of PR #63). A version without a FrankenPHP image slipping
        // past the validation through a racing transition additionally
        // rolls the update back — permanent, it would block every later
        // resolution.
        match crate::commands::services::mode::switch_project_container_state(&state, &id, None)
            .await
        {
            Ok(crate::domain::services::mode::manager::ProjectSwitch::Applied) => {
                // This internal reconciliation fully repaired the pod: a
                // pending gesture failure would otherwise keep demanding a
                // retry for work that completed (review of PR #63). The
                // neutral completion event refreshes the cached per-project
                // switch states — the arbitration can have flipped the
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
                // recorded under THIS project — its own successful toggle,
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
    let project = match state.projects.service.get_project(&id).await {
        Ok(project) => Some(project),
        Err(ProjectError::NotFound(_)) => None,
        Err(e) => return Err(e.into()),
    };
    state.projects.service.delete_project(&id).await?;
    // The deleted project's Octane watcher dies with its row: it must not
    // keep firing execs at the pod the sweep below removes (ADR 0018).
    state.projects.octane_watchers.write().await.remove(&id);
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
    // boot. The row is already gone, so the project reads as orphan — its
    // deletion tombstone, written by the service, keeps even a
    // reference-less remote residue discoverable by the sweep (review of
    // PR #63). A failure surfaces — the deletion itself is done, but the
    // user must know the pod is still up (the next switch or launch
    // retries the removal).
    crate::commands::services::mode::remove_orphan_units_if_container(&state).await?;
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
    // Reject overlapping generations: a second run must not flip the flag back to
    // `false` out from under the first and reopen the window for destructive
    // service ops. Compare-and-swap instead of a plain store.
    if state
        .generating_project
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(
            ProjectError::InvalidInput("A project is already being generated".into()).into(),
        );
    }
    state.emitter.emit_serialized(
        events::PROJECT_GENERATION_STATE,
        &typed_events::ProjectGenerationState { generating: true },
    );

    // Reset the flag (and emit) on every exit path, including if this future is
    // dropped mid-generation (cancellation/shutdown), via RAII.
    let _guard = GenerationGuard {
        flag: &state.generating_project,
        emitter: &state.emitter,
    };

    create_laravel_project_inner(&request, &state).await
}

async fn create_laravel_project_inner(
    request: &CreateLaravelProjectRequest,
    state: &State<'_, AppState>,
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

    // In Container mode the project is born switched on and its pod needs a
    // FrankenPHP image for the requested version: refused BEFORE the
    // pipeline runs, instead of a confirmed creation whose pod can never be
    // enabled (review of PR #63). Read under the mode switch lock like the
    // update validation. The mode read here also decides the born-on
    // intent persisted with the row below.
    let creation_mode = {
        let _mode_guard = state.mode_switch_lock.lock().await;
        // An unreadable mode must not default to Native and skip the
        // Container guard (review of PR #63).
        get_dev_mode(&state.db).await?
    };
    if creation_mode == DevMode::Container {
        crate::domain::services::mode::images::require_frankenphp_image(
            &request.project_name,
            &request.php_version,
        )?;
        // Reverb, Typesense and Garage have no per-project container Unit
        // yet: the empty Container plan below would silently drop their
        // only provisioning, so the selection is refused up front — with
        // the same message the singleton start guard gives (review of
        // PR #63).
        if let Some(singleton) = required_singletons(request).first() {
            return Err(crate::domain::services::singleton::container_mode_refusal(
                singleton.service_id(),
            )
            .into());
        }
    }

    // Gather current service status and build the pre-pipeline plan. In
    // Container mode the natives MUST stay stopped: the plan would install
    // or start native datastores (and its install guard would refuse
    // outright), while the pod members provide every dependency — no
    // native prerequisite runs (review of PR #63).
    let container_creation = creation_mode == DevMode::Container;
    let plan = if container_creation {
        PrePipelinePlan::empty()
    } else {
        let snapshot = gather_service_status(state).await;
        build_pre_pipeline_plan(&request.service_requirements(), &snapshot)
    };

    let pre_pipeline_steps = plan.step_count();
    let pipeline_step_count = LaravelPipeline::step_count(request);
    let total_steps = pre_pipeline_steps + pipeline_step_count;

    // Execute the pre-pipeline plan
    execute_pre_pipeline_plan(&plan, state, total_steps).await?;

    // Resolve service ports AFTER installations (newly installed services are now in DB)
    let service_ports = resolve_env_service_ports(
        &state.db,
        request.database.service_type(),
        &request.outdated_datastore_choices,
    )
    .await;

    // The database-creation step only acts on a native service observed
    // running at the port the .env will point at — fail-closed: in Container
    // mode the pod bootstraps the database from the .env (ADR 0016).
    let native_database = if container_creation {
        None
    } else {
        resolve_native_database(state, request.database.service_type(), &service_ports).await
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
        .create_project(CreateProjectRequest {
            name: request.project_name.clone(),
            path: project_path_str,
            watched_directory_id: Some(request.directory.clone()),
            // The birth gesture below is the ONLY writer of this flag: it
            // makes the intent durable under the mode switch lock as its
            // first mutation, so a creation finishing in Native needs no
            // fallible false-write afterwards — the flag simply never rose
            // (review of PR #63). Until the gesture runs, a concurrent
            // reconciliation births the row OFF like any watched project;
            // the gesture then deposits ON explicitly and converges.
            container_born_on: false,
            // The Octane feature installs laravel/octane below: the opt-in
            // is recorded at birth so the first deposit already runs
            // octane:start (ADR 0014).
            octane: request.octane,
        })
        .await?;

    // Build the actual pipeline with correct step_offset and the resolved
    // APP_URL. Migrations are skipped only when the selected DATABASE
    // itself is service-backed — SQLite needs no pod member and migrates
    // during generation regardless of a Redis/Valkey queue selection
    // (review of PR #63).
    let skip_service_migrations = container_creation
        && request.database != crate::domain::projects::generation::model::Database::Sqlite;
    let pipeline = LaravelPipeline::new(
        request.clone(),
        state.emitter.clone(),
        service_ports,
        pre_pipeline_steps,
        project.local_url.clone(),
        skip_service_migrations,
        native_database,
    );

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

    finalize_birth(
        state,
        &project,
        container_creation,
        &required_singletons(request),
        !required_datastore_types(request).is_empty(),
    )
    .await;

    Ok(project)
}

/// Creates a new Symfony project via composer create-project + configuration pipeline.
#[tauri::command]
#[specta::specta]
pub async fn create_symfony_project(
    request: CreateSymfonyProjectRequest,
    state: State<'_, AppState>,
) -> Result<Project> {
    // Same overlap guard as create_laravel_project: a second run must not
    // flip the flag back out from under the first.
    if state
        .generating_project
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(
            ProjectError::InvalidInput("A project is already being generated".into()).into(),
        );
    }
    state.emitter.emit_serialized(
        events::PROJECT_GENERATION_STATE,
        &typed_events::ProjectGenerationState { generating: true },
    );

    let _guard = GenerationGuard {
        flag: &state.generating_project,
        emitter: &state.emitter,
    };

    create_symfony_project_inner(&request, &state).await
}

async fn create_symfony_project_inner(
    request: &CreateSymfonyProjectRequest,
    state: &State<'_, AppState>,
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

    // Same pre-pipeline guard as the Laravel creation: in Container mode
    // the project is born switched on and its pod needs a FrankenPHP image
    // for the requested version, refused BEFORE the pipeline runs. The
    // Symfony request selects no singleton, so no singleton refusal exists.
    let creation_mode = {
        let _mode_guard = state.mode_switch_lock.lock().await;
        // An unreadable mode must not default to Native and skip the
        // Container guard (review of PR #63).
        get_dev_mode(&state.db).await?
    };
    if creation_mode == DevMode::Container {
        crate::domain::services::mode::images::require_frankenphp_image(
            &request.project_name,
            &request.php_version,
        )?;
    }

    // In Container mode the natives MUST stay stopped: the pod members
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
        // The pod member adopts the .env's port, so a native port is kept —
        // but it runs the pinned image, not the (stopped) native service:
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

    // Register in DB early to reserve the name and prevent the directory
    // watcher from racing to register the same project during generation.
    // This also resolves the authoritative local_url, whose hostname slug
    // names the database.
    let project_path = parent_dir.join(&request.project_name);
    let project_path_str = project_path.display().to_string();
    let project = state
        .projects
        .service
        .create_project(CreateProjectRequest {
            name: request.project_name.clone(),
            path: project_path_str,
            watched_directory_id: Some(request.directory.clone()),
            // Same birth contract as the Laravel creation: the birth
            // gesture below is the flag's only writer (review of PR #63).
            container_born_on: false,
            // Octane is a Laravel feature (ADR 0014).
            octane: false,
        })
        .await?;

    let pipeline = SymfonyPipeline::new(
        request.clone(),
        state.emitter.clone(),
        service_ports,
        pre_pipeline_steps,
        project.local_url.clone(),
        native_database,
    );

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

    finalize_birth(
        state,
        &project,
        container_creation,
        // The Symfony request selects no singleton, so no native debt can arise.
        &[],
        // A service-backed DATABASE_URL provisioned nothing in a Container
        // creation that finished in Native.
        request.database != crate::domain::projects::generation::model::Database::Sqlite,
    )
    .await;

    Ok(project)
}

/// Rolls back the provisional row after a failed pipeline.
///
/// A concurrent Container reconciliation can have deposited and started the
/// still-generating project — the row and its born-on intent land before
/// the pipeline. The orphan sweep builds its living set from the rows: it
/// only makes those Units orphans once the row is VERIFIABLY gone, so the
/// sweep runs after a successful deletion only; a sweep failure lands in
/// the cleanup slot like every deletion-driven sweep (review of PR #63).
async fn rollback_failed_generation(state: &State<'_, AppState>, project: &Project) {
    match state.projects.service.delete_project(&project.id).await {
        Ok(()) => {
            if let Err(cleanup) =
                crate::commands::services::mode::remove_orphan_units_if_container(state).await
            {
                warn!("[Projects] Rolled-back project's Units not removed: {cleanup}");
            }
        }
        Err(delete_err) => {
            // The provisional row survives — PUBLISHED, or the cached
            // project list would not show the row the user must delete
            // while an immediate retry hits AlreadyExists: no created
            // event ever fired, the pipeline having failed before it
            // (review of PR #63). Its born-on flag needs NO reset: the
            // row was created with the flag false and only a gesture
            // raises it — resetting here could race a concurrent ON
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
    state: &State<'_, AppState>,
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
    // mode must not fail the command — the requested version is simply
    // not persisted (unvalidated), the failure lands under the project
    // and the page's version selector retries (review of PR #63).
    let _mode_guard = state.mode_switch_lock.lock().await;
    let validated = match get_dev_mode(&state.db).await {
        Ok(DevMode::Container) => crate::domain::services::mode::images::require_frankenphp_image(
            &project.name,
            requested_php_version,
        ),
        Ok(_) => Ok(()),
        Err(e) => Err(crate::domain::services::error::ServiceError::InitFailed(
            format!("the mode could not be read to validate the PHP version: {e}"),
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
            // and no pod toggle ever applies it — only a successful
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

/// Runs the birth gesture and records the mode-crossing creation debts.
///
/// A project created through Fadogen in Container mode is born switched on
/// and deposits its Units at creation (ADR 0017). The gesture itself
/// reads the mode under the mode switch lock, so the decision and the
/// deposit are atomic across an in-flight transition — a switch still
/// holding the lock is waited out, and only a real Native mode skips
/// (review of PR #63). Best-effort past that: the project itself is
/// created either way, and the toggle on its page retries.
///
/// `native_singletons` are the singleton services the request provisioned
/// natively (empty when the request selects none), and
/// `container_needs_datastores` says whether a Container creation relied on
/// pod-provided datastores.
async fn finalize_birth(
    state: &State<'_, AppState>,
    project: &Project,
    container_creation: bool,
    native_singletons: &[crate::domain::services::singleton::ProjectSingleton],
    container_needs_datastores: bool,
) {
    let birth_outcome = crate::commands::services::mode::switch_project_container_state(
        state,
        &project.id,
        Some(true),
    )
    .await;

    // A creation that BEGAN in Native provisioned and relies on the native
    // singletons, and a switch to Container completing during the long
    // pipeline has stopped them — the deposited pod carries no Reverb,
    // Typesense or Garage Unit, so the generated application's selected
    // backend is down. The debt is recorded INDEPENDENTLY of the gesture
    // outcome: a failed or superseded birth gesture ran in Container mode
    // all the same, and only a proven Native mode (NotInContainerMode)
    // escapes the debt — the native singletons then keep running (review
    // of PR #63). Recorded BEFORE the failure arms below: the downgrade
    // guard then keeps a pod failure from displacing it. A Container
    // creation never gets here: its singleton selections were refused
    // before the pipeline.
    if !container_creation
        && !native_singletons.is_empty()
        && !matches!(
            birth_outcome,
            Ok(crate::domain::services::mode::manager::ProjectSwitch::NotInContainerMode)
        )
    {
        let names = native_singletons
            .iter()
            .map(|s| s.service_id().display_name())
            .collect::<Vec<_>>()
            .join(", ");
        let failure: crate::error::AppError =
            crate::domain::services::error::ServiceError::InitFailed(format!(
                "the project was created in Native mode using {names}, and the mode \
                 switched to Container during generation: these services have no \
                 per-project container Unit yet and are not running — switch back to \
                 Native mode to run them"
            ))
            .into();
        warn!(
            "[Projects] Project '{}' relies on native singletons unavailable in Container: {}",
            project.name, failure
        );
        state
            .record_project_error_scoped(
                &project.id,
                &failure,
                crate::state::ProjectErrorScope::NativeCreationDebt,
            )
            .await;
    }

    match birth_outcome {
        // The gesture's own serialized read IS the final mode decision,
        // and the gesture is the flag's only writer: NotInContainerMode
        // means the flag never rose — nothing to undo — while every
        // Container outcome already wrote it durably as the gesture's
        // first mutation (review of PR #63).
        //
        // But a creation that BEGAN in Container ran with the empty plan:
        // if the mode switched to Native during the long pipeline, the
        // native datastores were never installed or started, and a
        // service-backed database never migrated. The command still
        // reports the committed creation; the debt lands under the
        // project, where the page's own gesture (after switching back to
        // Container) or the project's deletion clears it (review of
        // PR #63). Requests needing no datastore (pure SQLite) carry no
        // debt: their Native and Container plans are identical.
        Ok(crate::domain::services::mode::manager::ProjectSwitch::NotInContainerMode)
            if container_creation && container_needs_datastores =>
        {
            let failure: crate::error::AppError =
                crate::domain::services::error::ServiceError::InitFailed(
                    "the project was created for Container mode but the mode is now Native: \
                     its native services were not provisioned and the service-backed \
                     migrations did not run — switch back to Container mode, or install \
                     and start the services and migrate manually"
                        .to_string(),
                )
                .into();
            warn!(
                "[Projects] Project '{}' was created for Container mode but finished in Native: {}",
                project.name, failure
            );
            state
                .record_project_error_scoped(
                    &project.id,
                    &failure,
                    crate::state::ProjectErrorScope::ContainerCreationDebt,
                )
                .await;
        }
        Ok(_) => {}
        // The creation itself committed — row, generated tree,
        // registration — so it is reported as the success it is (an Err
        // here would strand the frontend on a project it refuses to
        // navigate to, and a retry on AlreadyExists). But the failure must
        // not vanish into a log line: the deposited copy can already record
        // ON while the pod is down, and this path has no caller-visible
        // error — every born-on rollout failure, the permanent
        // NoFrankenphpImage and the transient start/proxy ones alike, lands
        // in the dashboard's reconciliation slot, where the next launch or
        // the page's own switch retries it (review of PR #63).
        // Superseded: the user switched the project OFF while its birth
        // gesture was pulling — the freshest state stands, nothing pending
        // (review of PR #63).
        Err(crate::error::AppError::Service(
            crate::domain::services::error::ServiceError::GestureSuperseded,
        )) => {
            warn!(
                "[Projects] Project '{}' birth gesture superseded by a newer gesture",
                project.name
            );
        }
        Err(failure) => {
            warn!(
                "[Projects] Project '{}' is born switched on but its pod rollout failed: {}",
                project.name, failure
            );
            // Recorded under THIS project, like every explicit-gesture
            // failure: the page's own successful toggle (or the project's
            // deletion) then clears it — a global entry would outlive both,
            // and only a confirmed NotFound suppresses the insertion
            // (review of PR #63).
            state
                .record_project_reconciliation_error(&project.id, &failure)
                .await;
            // Even failing BEFORE any reference copy lands loses nothing:
            // the gesture wrote the born-on flag as its first mutation (or
            // refused before anything moved), so the bulk resolution
            // behind the dashboard retry births the copy-less project as
            // asked (review of PR #63).
        }
    }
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
    state: &State<'_, AppState>,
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
async fn gather_service_status(state: &State<'_, AppState>) -> ServiceStatusSnapshot {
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
    state: &State<'_, AppState>,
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

    #[test]
    fn generation_guard_resets_flag_on_drop() {
        let flag = AtomicBool::new(true);
        let emitter: EventEmitter = std::sync::Arc::new(|_: &str, _: serde_json::Value| {});
        {
            let _guard = GenerationGuard {
                flag: &flag,
                emitter: &emitter,
            };
            assert!(
                flag.load(Ordering::Acquire),
                "flag is set during generation"
            );
        }
        assert!(
            !flag.load(Ordering::Acquire),
            "the guard must reset the flag on drop, even on cancellation"
        );
    }
}
