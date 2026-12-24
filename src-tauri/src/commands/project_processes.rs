use super::services::native_octane::follow_project_ports;
use crate::AppState;
use crate::domain::projects::{
    DevMode, Project, container_port,
    error::ProjectError,
    error::Result as ProjectResult,
    manual::ManualProcess,
    processes::{
        self, ProcessView,
        development::{self, ToolCommand},
        plan::{self, Command},
    },
    repository::SqliteProjectRepository,
    server::ProjectServer,
    toolchains::{self, RustAction},
};
use crate::error::Result;
use crate::infra::command::silent_cmd;
use std::env;
use std::path::Path;
use tauri::State;

#[tauri::command]
pub fn project_processes(id: String, state: State<'_, AppState>) -> Vec<ProcessView> {
    state.projects.processes.views(&id)
}

#[tauri::command]
pub async fn stop_project_processes(
    id: String,
    name: Option<String>,
    state: State<'_, AppState>,
) -> Result<()> {
    let processes = &state.projects.processes;
    let _guard = processes.gestures.lock().await;
    processes.stop(&id, name.as_deref());
    Ok(())
}

pub(crate) async fn process_path(project: &Project) -> ProjectResult<std::ffi::OsString> {
    let root = Path::new(&project.path);
    let mut dirs = Vec::new();
    match project.server {
        ProjectServer::LaravelRust => {
            toolchains::prepare(root, RustAction::Prepare)
                .await?
                .ready()?;
            dirs.push(toolchains::cargo_home()?.join("bin"));
        }
        ProjectServer::LaravelGo => {
            if let Some(dir) = toolchains::go::prepare().await?.parent() {
                dirs.push(dir.to_owned());
            }
        }
        _ => {
            return Err(ProjectError::InvalidInput(
                "Expected a Laravel Rust or Go project".into(),
            ));
        }
    }
    if let Some(dir) = toolchains::laravel::prepare(false).await?.parent() {
        dirs.push(dir.to_owned());
    }
    runtime_path(dirs).await
}

pub(crate) async fn runtime_path(
    dirs: Vec<std::path::PathBuf>,
) -> ProjectResult<std::ffi::OsString> {
    let vp = tokio::task::spawn_blocking(crate::domain::services::vp::service::vp_executable)
        .await
        .map_err(std::io::Error::other)?;
    project_path(dirs, vp.as_deref())
}

pub(crate) fn project_path(
    mut dirs: Vec<std::path::PathBuf>,
    vp: Option<&Path>,
) -> ProjectResult<std::ffi::OsString> {
    if let Some(bin) = vp.and_then(Path::parent) {
        dirs.push(bin.to_owned());
    }
    dirs.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
    env::join_paths(dirs).map_err(|e| ProjectError::InvalidInput(e.to_string()))
}

pub(super) fn npm() -> std::process::Command {
    silent_cmd(if cfg!(windows) { "npm.cmd" } else { "npm" })
}

#[tauri::command]
pub async fn start_project_processes(
    id: String,
    name: Option<String>,
    state: State<'_, AppState>,
) -> Result<()> {
    let processes = &state.projects.processes;
    let _guard = processes.gestures.lock().await;
    let project = state.projects.service.get_project(&id).await?;
    if project.mode != DevMode::Native {
        return Err(ProjectError::InvalidInput("Expected a native project".into()).into());
    }
    let repo = SqliteProjectRepository::new(state.db.clone());
    let manual = repo.manual_processes(&id).await?;
    if !matches!(
        project.server,
        ProjectServer::LaravelGo | ProjectServer::LaravelRust
    ) || name
        .as_ref()
        .is_some_and(|target| manual.iter().any(|entry| &entry.name == target))
    {
        return start_native_tools(&state, &project, &manual, name.as_deref()).await;
    }
    let root = Path::new(&project.path);
    let stack = compiled_stack(&project, &manual, name.as_deref()).await?;
    let path = processes.setup(process_path(&project)).await?;
    if let Some(manager) = stack.install {
        let mut install = package_manager(manager);
        install.current_dir(root).env("PATH", &path).arg("install");
        processes
            .setup(processes.run_setup(install, &format!("{manager} install")))
            .await?;
    }
    let _mode = state.mode_switch_lock.lock().await;
    let fresh = state.projects.service.get_project(&id).await?;
    if fresh.mode != project.mode || fresh.server != project.server || fresh.path != project.path {
        return Err(ProjectError::InvalidInput("The project changed during setup".into()).into());
    }
    let current = compiled_stack(&fresh, &manual, name.as_deref()).await?;
    if stack.processes != current.processes {
        return Err(ProjectError::InvalidInput(
            "The development processes changed during setup".into(),
        )
        .into());
    }
    for process in current.processes {
        if processes.is_running(&id, &process.name) {
            continue;
        }
        let port = if process.server {
            Some(container_port::process_port(&repo, &id).await?)
        } else {
            None
        };
        let mut cmd = starter_command(&project, &process, &path, port)?;
        processes.identify(&mut cmd).await?;
        processes
            .start(&id, &process.name, cmd, port)
            .map_err(ProjectError::from)?;
        if !matches!(process.command, Command::Script(..)) {
            processes.watch(&id, &process.name, root, process.command)?;
        }
        if process.server {
            follow_project_ports(&state, &id).await;
        }
    }
    drop(_mode);
    if name.is_none() {
        start_native_tools(&state, &project, &manual, None).await?;
    }
    Ok(())
}

#[tauri::command]
pub fn project_activity(
    state: State<'_, AppState>,
) -> std::collections::BTreeMap<String, processes::ProjectActivity> {
    state.projects.processes.activity()
}

#[tauri::command]
pub async fn project_proxy_notice(
    id: String,
    state: State<'_, AppState>,
) -> Result<Option<crate::domain::projects::trusted_proxy::ProxyNotice>> {
    let project = state.projects.service.get_project(&id).await?;
    if project.mode != DevMode::Native {
        return Ok(None);
    }
    Ok(
        crate::domain::projects::trusted_proxy::notice(project.server, Path::new(&project.path))
            .await
            .map_err(ProjectError::from)?,
    )
}

fn user_command(entry: &ManualProcess, project: &Project) -> std::process::Command {
    #[cfg(windows)]
    let mut command = silent_cmd("cmd.exe");
    #[cfg(windows)]
    command.args(["/D", "/S", "/C", &entry.command]);
    #[cfg(not(windows))]
    let mut command = silent_cmd("/bin/sh");
    #[cfg(not(windows))]
    command.args(["-c", &entry.command]);
    command
        .current_dir(&project.path)
        .env("APP_URL", &project.local_url);
    if let Some(port) = entry.port {
        let port = port.to_string();
        command
            .env("PORT", &port)
            .env("SERVER_PORT", port)
            .env("SERVER_HOST", "127.0.0.1");
    }
    command
}

fn manual_commands(manual: &[ManualProcess]) -> Vec<(String, String)> {
    manual
        .iter()
        .map(|m| (m.name.clone(), m.command.clone()))
        .collect()
}

async fn compiled_stack(
    project: &Project,
    manual: &[ManualProcess],
    target: Option<&str>,
) -> Result<plan::Stack> {
    let root = std::path::PathBuf::from(&project.path);
    let kind = project.server;
    let overrides = manual_commands(manual);
    let target = target.map(str::to_owned);
    let stack = tokio::task::spawn_blocking(move || {
        plan::native(&root, kind, &overrides, target.as_deref())
    })
    .await
    .map_err(std::io::Error::other)?
    .map_err(ProjectError::InvalidInput)?;
    Ok(stack)
}

async fn start_native_tools(
    state: &AppState,
    project: &Project,
    manual: &[ManualProcess],
    target: Option<&str>,
) -> Result<()> {
    let path = state
        .projects
        .processes
        .setup(runtime_path(Vec::new()))
        .await?;
    let _mode = state.mode_switch_lock.lock().await;
    let fresh = state.projects.service.get_project(&project.id).await?;
    if fresh.mode != DevMode::Native
        || fresh.path != project.path
        || fresh.server != project.server
        || fresh.manual_port != project.manual_port
    {
        return Err(ProjectError::InvalidInput("The project changed during setup".into()).into());
    }
    let processes = &state.projects.processes;
    if fresh.supports_development_tools() && target.is_none_or(|name| name.starts_with("dev:")) {
        // Never trust a cached plan or a script supplied by the WebView.
        let root = std::path::PathBuf::from(&fresh.path);
        let url = fresh.local_url.clone();
        let overrides = manual_commands(manual);
        let detected =
            tokio::task::spawn_blocking(move || development::discover(&root, &url, &overrides))
                .await
                .map_err(std::io::Error::other)?;
        if target.is_some_and(|name| !detected.launches.iter().any(|entry| entry.name == name))
            || (detected.launches.is_empty() && manual.is_empty())
        {
            return Err(ProjectError::InvalidInput(
                "No matching development process is ready. Check the project settings.".into(),
            )
            .into());
        }
        let mut prepared = Vec::new();
        for entry in detected.launches {
            if target.is_some_and(|name| name != entry.name)
                || processes.is_running(&fresh.id, entry.name)
            {
                continue;
            }
            let command = match entry.command {
                ToolCommand::Php(args) => {
                    let version =
                        super::services::native_octane::project_php_version(state, &fresh).await?;
                    let mut php = crate::infra::paths::php_command(&version)?;
                    detected.php_environment.apply(&mut php);
                    php.args(args);
                    php
                }
                ToolCommand::Script {
                    manager,
                    script,
                    vite,
                } => script_command(manager, script, vite)?,
            };
            let mut command = configure_tool(command, &fresh, entry.name, &path)?;
            processes.identify(&mut command).await?;
            prepared.push((entry.name, command));
        }
        for (name, cmd) in prepared {
            processes
                .start(&fresh.id, name, cmd, None)
                .map_err(ProjectError::from)?;
        }
    }
    for entry in manual {
        if target.is_some_and(|name| name != entry.name)
            || processes.is_running(&project.id, &entry.name)
        {
            continue;
        }
        if let Some(port) = entry.port
            && !crate::domain::services::core::port_check::is_port_bindable(port)
        {
            return Err(
                ProjectError::InvalidInput(format!("Port {port} is already in use")).into(),
            );
        }
        let mut command = user_command(entry, project);
        command.env("PATH", &path);
        processes.identify(&mut command).await?;
        processes
            .start(&project.id, &entry.name, command, entry.port)
            .map_err(ProjectError::from)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn manual_processes(
    id: String,
    state: State<'_, AppState>,
) -> Result<Vec<ManualProcess>> {
    Ok(SqliteProjectRepository::new(state.db.clone())
        .manual_processes(&id)
        .await?)
}

#[tauri::command]
pub async fn save_project_process(
    id: String,
    previous: Option<String>,
    process: ManualProcess,
    state: State<'_, AppState>,
) -> Result<()> {
    edit_process(&state, &id, previous.as_deref(), Some(&process)).await
}

#[tauri::command]
pub async fn remove_project_process(
    id: String,
    name: String,
    state: State<'_, AppState>,
) -> Result<()> {
    edit_process(&state, &id, Some(&name), None).await
}

async fn edit_process(
    state: &AppState,
    id: &str,
    previous: Option<&str>,
    process: Option<&ManualProcess>,
) -> Result<()> {
    let processes = &state.projects.processes;
    let _guard = processes.gestures.lock().await;
    let _mode = state.mode_switch_lock.lock().await;
    let project = state.projects.service.get_project(id).await?;
    if project.mode != DevMode::Native {
        return Err(ProjectError::InvalidInput("Expected a native project".into()).into());
    }
    let repo = SqliteProjectRepository::new(state.db.clone());
    if let Some(process) = process {
        repo.save_process(id, previous, process).await?;
    } else if let Some(name) = previous {
        repo.remove_process(id, name).await?;
    }
    if let Some(name) = previous {
        processes.forget(id, name);
    }
    follow_project_ports(state, id).await;
    Ok(())
}

pub(crate) fn starter_command(
    project: &Project,
    process: &plan::Process,
    path: &std::ffi::OsStr,
    port: Option<u16>,
) -> Result<std::process::Command> {
    let mut cmd = match &process.command {
        Command::Script(manager, script) => script_command(manager, script, process.vite)?,
        Command::CargoRun => {
            let mut cmd = silent_cmd("cargo");
            cmd.arg("run");
            cmd
        }
        Command::GoRun => {
            let mut cmd = silent_cmd("go");
            cmd.args(["run", "-v", "."]);
            cmd
        }
    };
    if process.server && project.server == ProjectServer::LaravelRust {
        cmd.env("CARGO_TERM_PROGRESS_WHEN", "always")
            .env("CARGO_TERM_PROGRESS_WIDTH", "96");
    }
    let mut cmd = configure_tool(cmd, project, &process.name, path)?;
    if let Some(port) = port {
        cmd.env("SERVER_HOST", "127.0.0.1")
            .env("SERVER_PORT", port.to_string());
    }
    Ok(cmd)
}

fn package_manager(manager: &str) -> std::process::Command {
    match manager {
        "npm" => npm(),
        "pnpm" | "yarn" if cfg!(windows) => silent_cmd(format!("{manager}.cmd")),
        _ => silent_cmd(manager),
    }
}

fn script_command(manager: &str, script: &str, vite: bool) -> Result<std::process::Command> {
    let mut cmd = package_manager(manager);
    cmd.args(["run", script]);
    if vite {
        if manager == "npm" {
            cmd.arg("--");
        }
        cmd.arg("--config")
            .arg(processes::vite::localhost_config().map_err(ProjectError::from)?);
    }
    Ok(cmd)
}

fn configure_tool(
    mut cmd: std::process::Command,
    project: &Project,
    name: &str,
    path: &std::ffi::OsStr,
) -> Result<std::process::Command> {
    cmd.current_dir(&project.path)
        .env("LARAVEL_CLI_UPDATE_ATTEMPTED", "1")
        .env("APP_URL", &project.local_url)
        .env("PATH", path);
    if name == "dev:vite" {
        // Vite resolves modules against long paths and returns 404 for its own
        // client when the working directory contains a Windows 8.3 alias.
        #[cfg(windows)]
        cmd.current_dir(dunce::canonicalize(&project.path)?);
        let (cert, key) = crate::domain::services::caddy::pki::vite_certificate(project)?;
        cmd.env("VITE_DEV_SERVER_CERT", cert)
            .env("VITE_DEV_SERVER_KEY", key);
    }

    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_vp_install_supplies_npm_before_the_inherited_path() {
        let bin = tempfile::tempdir().unwrap();
        let toolchain = bin.path().join("toolchain");
        let vp = bin.path().join("vp");
        let path = project_path(vec![toolchain.clone()], Some(&vp)).unwrap();
        let mut entries = env::split_paths(&path);
        assert_eq!(entries.next().unwrap(), toolchain);
        assert_eq!(entries.next().unwrap(), bin.path());
        let manual = project_path(Vec::new(), Some(&vp)).unwrap();
        assert_eq!(env::split_paths(&manual).next().unwrap(), bin.path());
    }
}
