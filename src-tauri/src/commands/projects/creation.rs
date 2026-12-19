use super::*;

use std::path::{Path, PathBuf};
mod registration;
mod services;
#[cfg(test)]
mod tests;
use registration::{finalize_birth, finish_generation};
use services::{gather_service_status, prepare_services, resolve_generation_tooling};

fn watched_path(
    directories: &[WatchedDirectory],
    id: &str,
) -> crate::domain::projects::error::Result<PathBuf> {
    directories
        .iter()
        .find(|dir| dir.id == id)
        .map(|dir| PathBuf::from(&dir.path))
        .ok_or_else(|| ProjectError::NotFound(format!("Watched directory not found: {id}")))
}

fn reservation(
    parent: &Path,
    directory: &str,
    name: &str,
    mode: DevMode,
    octane: bool,
) -> CreateProjectRequest {
    CreateProjectRequest {
        name: name.into(),
        path: parent.join(name).display().to_string(),
        watched_directory_id: Some(directory.into()),
        mode,
        // The birth gesture alone switches the provisional row on under the mode lock.
        container_born_on: false,
        octane,
    }
}

async fn available_directory(state: &AppState, directory: &str, name: &str) -> Result<PathBuf> {
    let dirs = state.projects.service.list_watched_directories().await?;
    let parent = watched_path(&dirs, directory)?;
    if !state
        .projects
        .service
        .check_project_name_available(directory, name)
        .await?
    {
        return Err(ProjectError::AlreadyExists(name.into()).into());
    }
    Ok(parent)
}

pub(super) async fn create_http_project_inner(
    state: &AppState,
    directory: &str,
    name: &str,
    language: HttpLanguage,
) -> Result<Project> {
    crate::domain::projects::model::validate_project_name(name)?;
    let parent = available_directory(state, directory, name).await?;
    let row = reservation(&parent, directory, name, DevMode::Native, false);
    let project = state.projects.service.create_project(row).await?;
    if let Err(e) = delivery::http(&parent.join(name), language).await {
        registration::rollback_failed_generation(state, &project).await;
        return Err(e.into());
    }
    registration::publish_project(state, &project).await;
    Ok(project)
}

async fn prepare_creation(
    state: &AppState,
    directory: &str,
    name: &str,
    mode: DevMode,
    php_version: &str,
    octane: bool,
) -> Result<(PathBuf, CreateProjectRequest)> {
    let parent = available_directory(state, directory, name).await?;
    if mode == DevMode::Container || octane {
        crate::domain::services::mode::images::require_frankenphp_image(name, php_version)?;
    }
    // The form opens on the last mode chosen there. A failure only costs
    // the next form its preselection.
    if let Err(e) =
        crate::domain::settings::repository::set_last_project_mode(&state.db, mode).await
    {
        warn!("[Projects] Last creation mode not persisted: {e}");
    }

    let row = reservation(&parent, directory, name, mode, octane);
    Ok((parent, row))
}

pub(super) async fn create_laravel_project_inner(
    request: &CreateLaravelProjectRequest,
    state: &AppState,
) -> Result<Project> {
    // Validate untrusted IPC input before it touches the filesystem or composer args.
    request.validate()?;

    let creation_mode = request.mode;
    let (parent_dir, row) = prepare_creation(
        state,
        &request.directory,
        &request.project_name,
        creation_mode,
        &request.php_version,
        request.octane,
    )
    .await?;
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
    let (mut service_ports, native_database) = prepare_services(
        state,
        &plan,
        LaravelPipeline::step_count(request),
        container_creation,
        request.database.service_type(),
        &request.outdated_datastore_choices,
    )
    .await?;
    service_ports.garage_in_pod = container_creation && asked.garage && !native_builds.garage;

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
    let project = state.projects.service.reserve_php_project(row).await?;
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

    let project = finish_generation(
        state,
        project,
        &request.php_version,
        pipeline.run(&parent_dir).await,
    )
    .await?;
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

pub(super) async fn create_symfony_project_inner(
    request: &CreateSymfonyProjectRequest,
    state: &AppState,
) -> Result<Project> {
    // Validate untrusted IPC input before it touches the filesystem or composer args.
    request.validate()?;

    let creation_mode = request.mode;
    let (parent_dir, row) = prepare_creation(
        state,
        &request.directory,
        &request.project_name,
        creation_mode,
        &request.php_version,
        false,
    )
    .await?;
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
    let (mut service_ports, native_database) = prepare_services(
        state,
        &plan,
        SymfonyPipeline::step_count(request),
        container_creation,
        request.database.service_type(),
        &request.outdated_datastore_choices,
    )
    .await?;
    if container_creation {
        // The pod member adopts the .env's port, so a native port is kept,
        // but it runs the pinned image, not whatever the native service is:
        // a native serverVersion would make Doctrine target the wrong
        // platform. Cleared, so the URL falls back to the image version.
        service_ports.db_server_version = None;
    }

    // Same ordering as the Laravel creation: after the pre-pipeline plan,
    // before the row is reserved. No Symfony step drives vp, so it is not
    // located.
    let tooling = resolve_generation_tooling(&request.php_version, None)?;

    let project = state.projects.service.reserve_php_project(row).await?;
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

    let project = finish_generation(
        state,
        project,
        &request.php_version,
        pipeline.run(&parent_dir).await,
    )
    .await?;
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
