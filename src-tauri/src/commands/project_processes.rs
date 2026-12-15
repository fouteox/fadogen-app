use super::services::native_octane::follow_project_ports;
use crate::AppState;
use crate::domain::projects::{
    DevMode, Project, container_port,
    error::ProjectError,
    error::Result as ProjectResult,
    processes::{
        ProcessView,
        plan::{self, Command},
    },
    repository::SqliteProjectRepository,
    server::ProjectServer,
    toolchains::{self, RustAction, RustStatus},
};
use crate::error::Result;
use crate::infra::command::silent_cmd;
use std::env;
use std::path::Path;
use tauri::State;

#[tauri::command]
#[specta::specta]
pub fn project_processes(id: String, state: State<'_, AppState>) -> Vec<ProcessView> {
    state.projects.processes.views(&id)
}

#[tauri::command]
#[specta::specta]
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

async fn process_path(project: &Project) -> ProjectResult<std::ffi::OsString> {
    let root = Path::new(&project.path);
    let mut dirs = Vec::new();
    match project.server {
        ProjectServer::LaravelRust => {
            if toolchains::prepare(root, RustAction::Prepare).await? != RustStatus::Ready {
                return Err(ProjectError::InvalidInput(
                    "Check the Rust toolchain on the project page".into(),
                ));
            }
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
    let vp = tokio::task::spawn_blocking(crate::domain::services::vp::service::vp_executable)
        .await
        .map_err(std::io::Error::other)?;
    project_path(dirs, vp.as_deref())
}

fn project_path(
    mut dirs: Vec<std::path::PathBuf>,
    vp: Option<&Path>,
) -> ProjectResult<std::ffi::OsString> {
    if let Some(bin) = vp.and_then(Path::parent) {
        dirs.push(bin.to_owned());
    }
    dirs.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
    env::join_paths(dirs).map_err(|e| ProjectError::InvalidInput(e.to_string()))
}

fn npm() -> std::process::Command {
    silent_cmd(if cfg!(windows) { "npm.cmd" } else { "npm" })
}

#[tauri::command]
#[specta::specta]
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
    let root = Path::new(&project.path);
    let manifest = match tokio::fs::read_to_string(root.join("package.json")).await {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(ProjectError::from(error).into()),
    };
    let plan = plan::plan(project.server, manifest.as_deref())
        .map_err(|e| ProjectError::InvalidInput(e.to_string()))?;
    let path = processes.setup(process_path(&project)).await?;
    if manifest.is_some() && !root.join("node_modules").is_dir() {
        let mut install = npm();
        install.current_dir(root).env("PATH", &path).arg("install");
        processes.setup(processes.install(install)).await?;
    }
    let _mode = state.mode_switch_lock.lock().await;
    let fresh = state.projects.service.get_project(&id).await?;
    if fresh.mode != project.mode || fresh.server != project.server || fresh.path != project.path {
        return Err(ProjectError::InvalidInput("The project changed during setup".into()).into());
    }
    let repo = SqliteProjectRepository::new(state.db.clone());
    for process in plan {
        if name.as_ref().is_some_and(|target| target != &process.name)
            || processes.is_running(&id, &process.name)
        {
            continue;
        }
        let mut cmd = match &process.command {
            Command::Npm(script) => {
                let mut cmd = npm();
                cmd.args(["run", script]);
                cmd
            }
            Command::CargoRun => {
                let mut cmd = silent_cmd("cargo");
                cmd.arg("run");
                cmd
            }
            Command::GoRun => {
                let mut cmd = silent_cmd("go");
                cmd.args(["run", "."]);
                cmd
            }
        };
        cmd.current_dir(root)
            .env("APP_URL", &project.local_url)
            .env("PATH", &path);
        if process.name == "dev:vite" {
            let (cert, key) = crate::domain::services::caddy::pki::vite_certificate(&project)?;
            cmd.env("VITE_DEV_SERVER_CERT", cert)
                .env("VITE_DEV_SERVER_KEY", key);
        }
        let port = if process.server {
            let port = container_port::process_port(&repo, &id).await?;
            cmd.env("SERVER_HOST", "127.0.0.1")
                .env("SERVER_PORT", port.to_string());
            Some(port)
        } else {
            None
        };
        processes.identify(&mut cmd).await?;
        processes
            .start(&id, &process.name, &mut cmd, port)
            .map_err(ProjectError::from)?;
        if !matches!(process.command, Command::Npm(_)) {
            processes.watch(&id, &process.name, root, cmd, process.command)?;
        }
        if process.server {
            follow_project_ports(&state, &id).await;
        }
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn project_activity(
    state: State<'_, AppState>,
) -> std::collections::BTreeMap<String, crate::domain::projects::processes::Status> {
    state.projects.processes.activity()
}

#[tauri::command]
#[specta::specta]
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
    }
}
