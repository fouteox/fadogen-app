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
use crate::domain::projects::generation::{delivery, laravel_cli};
use crate::domain::projects::listing::ProjectListEntry;
use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::projects::model::{CreateProjectRequest, Project, WatchedDirectory};
use crate::domain::projects::server::ProjectServer;
use crate::domain::projects::service::{
    on_project_registered, on_projects_registered_batch, reconcile_project_caddyfile,
};
use crate::domain::projects::toolchains::inventory::{CompilerInfo, CompilerLanguage};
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

mod creation;
mod deletion;
mod gate;
mod octane;
mod version;
use creation::{create_laravel_project_inner, create_symfony_project_inner};
pub(crate) use gate::generate;
pub(crate) use octane::apply_project_octane;
#[cfg(test)]
pub(crate) use version::persist_php_version;

/// Opens a directory picker and watches the selected directory.
#[tauri::command]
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
pub async fn list_watched_directories(state: State<'_, AppState>) -> Result<Vec<WatchedDirectory>> {
    Ok(state.projects.service.list_watched_directories().await?)
}

/// Removes a watched directory and its projects.
#[tauri::command]
pub async fn remove_watched_directory(id: String, state: State<'_, AppState>) -> Result<()> {
    deletion::remove_watched_directory(id, state).await
}

/// Lists all projects and marks unrecognized watched folders.
#[tauri::command]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<ProjectListEntry>> {
    Ok(state.projects.service.list_entries().await?)
}

/// Gets a single project by ID.
#[tauri::command]
pub async fn get_project(id: String, state: State<'_, AppState>) -> Result<Project> {
    Ok(state.projects.service.get_project(&id).await?)
}

/// Records that the developer acknowledged the data notice for this
/// project. The dialog opens once per project, before its first passage
/// into the Container mode: it announces the copy the switch performs and
/// the divergence of the two storages afterwards (ADR 0025). Silencing it
/// for every project is a separate settings flag the same dialog offers.
#[tauri::command]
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
pub async fn get_compiler(language: CompilerLanguage) -> Result<Option<CompilerInfo>> {
    Ok(toolchains::inventory::detect(language).await?)
}

#[tauri::command]
pub async fn prepare_project_go(id: String, state: State<'_, AppState>) -> Result<()> {
    native_project(&state, &id, ProjectServer::LaravelGo).await?;
    toolchains::go::prepare().await?;
    Ok(())
}

#[tauri::command]
pub async fn prepare_project_rust(
    id: String,
    action: RustAction,
    state: State<'_, AppState>,
) -> Result<RustStatus> {
    let project = native_project(&state, &id, ProjectServer::LaravelRust).await?;
    Ok(toolchains::prepare(project.path.as_ref(), action).await?)
}

#[tauri::command]
pub async fn detect_project_server(id: String, state: State<'_, AppState>) -> Result<Project> {
    let _mode = state.mode_switch_lock.lock().await;
    let previous = state.projects.service.get_project(&id).await?;
    if previous.mode != DevMode::Native {
        return Err(ProjectError::InvalidInput("Expected a native project".into()).into());
    }
    let project = state.projects.service.detect_server(&id).await?;
    if previous.server != project.server {
        server_changed(&state)(id).await;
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
pub async fn set_project_octane(
    id: String,
    octane: bool,
    state: State<'_, AppState>,
) -> Result<Project> {
    apply_project_octane(&state, &id, octane).await
}

/// Updates a project's PHP version.
#[tauri::command]
pub async fn update_project(
    id: String,
    php_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<Project> {
    version::update_project(id, php_version, state).await
}

/// Deletes a project.
#[tauri::command]
pub async fn delete_project(id: String, state: State<'_, AppState>) -> Result<()> {
    deletion::delete_project(id, state).await
}

/// Checks if a project name is available in the given watched directory.
#[tauri::command]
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

/// Creates a Laravel PHP, Rust or Go application with the official installer.
#[tauri::command]
pub async fn create_laravel_cli_project(
    request: laravel_cli::Request,
    state: State<'_, AppState>,
) -> Result<Project> {
    generate(&state, async || {
        creation::cli::create(&state, &request).await
    })
    .await
}

/// Creates a new Laravel project via composer create-project + full configuration pipeline.
#[tauri::command]
pub async fn create_laravel_project(
    request: CreateLaravelProjectRequest,
    state: State<'_, AppState>,
) -> Result<Project> {
    generate(&state, async || {
        create_laravel_project_inner(&request, &state).await
    })
    .await
}

/// Creates a new Symfony project via composer create-project + configuration pipeline.
#[tauri::command]
pub async fn create_symfony_project(
    request: CreateSymfonyProjectRequest,
    state: State<'_, AppState>,
) -> Result<Project> {
    generate(&state, async || {
        create_symfony_project_inner(&request, &state).await
    })
    .await
}

/// What follows a project whose server changed, under the mode switch lock.
fn server_changed(state: &AppState) -> crate::domain::projects::watcher::ServerChanged {
    let processes = state.projects.processes.clone();
    let pool = state.db.clone();
    let caddy = state.caddy.running.clone();
    let tunnels = state.tunnels.clone();
    std::sync::Arc::new(move |id| {
        let (processes, pool) = (processes.clone(), pool.clone());
        let (caddy, tunnels) = (caddy.clone(), tunnels.clone());
        Box::pin(async move {
            processes.stop(&id, None);
            super::services::native_octane::render_project_again(&pool, &caddy, &tunnels, &id)
                .await;
        })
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
        mode_lock: state.mode_switch_lock.clone(),
        server_changed: server_changed(state),
        project_errors: state.project_reconciliation_errors.clone(),
    }
}
