use super::*;
mod services;
use crate::domain::projects::generation::process::CommandRunner;
use crate::domain::projects::{server, versions_file};
use crate::infra::{command::silent_cmd, paths};
use laravel_cli::{Language, Request};
use std::process::Stdio;

async fn prepare_path(
    state: &AppState,
    request: &Request,
    stage: &Path,
) -> Result<std::ffi::OsString> {
    let mut dirs = Vec::new();
    match request.language {
        Language::Php => {
            let version = &request
                .php
                .as_ref()
                .ok_or_else(|| ProjectError::InvalidInput("Missing PHP options".into()))?
                .version;
            let installed = php::repository::get_installed_php_versions(&state.db).await?;
            if !installed.contains(version) {
                return Err(
                    ProjectError::InvalidInput("Select an installed PHP version".into()).into(),
                );
            }
            // The php and composer shims search the working directory and its parents.
            versions_file::write_tool_versions_file(stage, version)?;
            dirs.push(paths::shims_dir()?);
        }
        Language::Rust => {
            // There is no manifest until the installer has downloaded the starter.
            let probe = tempfile::tempdir()?;
            std::fs::write(
                probe.path().join("Cargo.toml"),
                r#"[package]
edition = "2024"
rust-version = "1.99"
"#,
            )?;
            toolchains::prepare(probe.path(), RustAction::Prepare)
                .await?
                .ready()?;
            dirs.push(toolchains::cargo_home()?.join("bin"));
        }
        Language::Go => {
            if let Some(bin) = toolchains::go::prepare().await?.parent() {
                dirs.push(bin.to_owned());
            }
        }
    }
    Ok(crate::commands::project_processes::runtime_path(dirs).await?)
}

pub(in crate::commands::projects) async fn create(
    state: &AppState,
    request: &Request,
) -> Result<Project> {
    request.args()?;
    let name = &request.project_name;
    let directory = &request.directory;
    let service = &state.projects.service;
    let parent = if request.force() {
        watched_path(&service.list_watched_directories().await?, directory)?
    } else {
        available_directory(state, directory, name).await?
    };
    let extensions = request.extensions.as_ref();
    let mode = extensions.map_or(DevMode::Native, |e| e.mode);
    let octane = extensions.is_some_and(|e| e.octane);
    if let Some(php) = &request.php
        && (mode == DevMode::Container || octane)
    {
        crate::domain::services::mode::images::require_frankenphp_image(name, &php.version)?;
    }
    let target = parent.join(name);
    let stage = tempfile::Builder::new()
        .prefix(".fadogen-new-")
        .tempdir_in(&parent)?;
    let path = prepare_path(state, request, stage.path()).await?;
    let binary = toolchains::laravel::prepare(false).await?;
    let root = scaffold(&binary, &path, stage.path(), request, &state.emitter).await?;

    // Keep an existing native project's identity when --force was explicitly selected.
    let existing = service
        .get_project_by_path(&target.to_string_lossy())
        .await?;
    let reserved = existing.is_none();
    let project = match existing {
        Some(project)
            if request.force()
                && project.mode == DevMode::Native
                && mode == DevMode::Native
                && !project.octane
                && matches!(project.server, ProjectServer::Php | ProjectServer::Custom)
                && state.projects.processes.views(&project.id).is_empty() =>
        {
            project
        }
        Some(_) => return Err(ProjectError::AlreadyExists(name.clone()).into()),
        None => {
            let row = reservation(&parent, directory, name, mode, octane);
            if request.php.is_some() {
                service.reserve_php_project(row).await?
            } else {
                service.create_project(row).await?
            }
        }
    };
    let configured = async {
        let mut birth = None;
        if let Some(extra) = extensions {
            let prepared = services::prepare(state, request, extra).await?;
            if let Some(options) = request.php.as_ref().filter(|_| octane) {
                crate::commands::services::native_octane::prepare_frankenphp(
                    state,
                    &options.version,
                )
                .await?;
            }
            let tooling = request
                .php
                .as_ref()
                .map(|options| {
                    resolve_generation_tooling(
                        &options.version,
                        crate::domain::services::vp::service::vp_executable(),
                        octane,
                    )
                })
                .transpose()?;
            laravel_cli::extensions::Installation {
                request,
                root: &root,
                path: &path,
                ports: &prepared.ports,
                native: prepared.native.as_ref(),
                tooling: tooling.as_ref(),
                url: &project.local_url,
                emitter: &state.emitter,
            }
            .configure(&SpawningCommands)
            .await?;
            birth = ProjectTarget::at_birth(mode, extra.cache_engine(), prepared.builds);
        }
        delivery::cli(&root, request).await?;
        laravel_cli::publish(&root, &target, request.force())?;
        Ok::<_, crate::error::AppError>(birth)
    }
    .await;
    let birth = match configured {
        Err(e) => {
            if reserved {
                registration::rollback_failed_generation(state, &project).await;
            }
            return Err(e);
        }
        Ok(birth) => birth,
    };
    if !reserved && octane {
        service.set_octane(&project.id, true).await?;
    }
    let project = service.detect_server(&project.id).await?;
    if let Some(php) = &request.php {
        let project = finish_generation(state, project, &php.version, Ok(target)).await?;
        if crate::commands::services::native_octane::wants_native_octane(&project) {
            crate::commands::services::native_octane::launch_native_octane(
                state,
                &project,
                crate::commands::services::native_octane::FailedStart::TurnsOctaneOff,
            )
            .await;
        }
        if let Some(birth) = birth {
            finalize_birth(state, &project, birth).await;
        }
        return Ok(project);
    }
    registration::publish_project(state, &project).await;
    Ok(project)
}

async fn scaffold(
    binary: &Path,
    path: &std::ffi::OsStr,
    stage: &Path,
    request: &Request,
    emitter: &EventEmitter,
) -> Result<PathBuf> {
    let mut cmd = silent_cmd(binary);
    cmd.current_dir(stage)
        .env("LARAVEL_CLI_UPDATE_ATTEMPTED", "1")
        .env("PATH", path)
        .stdin(Stdio::null())
        .args(request.args()?);
    SpawningCommands
        .run(cmd, "laravel new", Some(emitter))
        .await?;
    let root = stage.join(&request.project_name);
    if !root.symlink_metadata()?.is_dir() || server::detect(&root).await? != request.server() {
        return Err(ProjectError::InvalidInput(
            "Laravel CLI returned an unexpected project type".into(),
        )
        .into());
    }

    Ok(root)
}

#[cfg(test)]
mod tests;
