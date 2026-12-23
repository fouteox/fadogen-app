//! The native Octane server of each project, driven on the live application
//! state (ADR 0028): started when a native project has Octane on, at the
//! launch, when the flag is turned on and when the project comes back from
//! the Container mode, and stopped in every other case.

use std::path::{Path, PathBuf};

use tauri::State;

use crate::AppState;
use crate::domain::projects::container_port::ensure_octane_ports;
use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::projects::{DevMode, Project};
use crate::domain::services::caddy;
use crate::domain::services::error::{Result as ServiceResult, ServiceError};
use crate::domain::services::php::native_octane::{self, NativeOctaneState, OctaneLaunch};
use crate::domain::services::php::repository as php_repo;
use crate::error::Result;
use crate::infra::paths;

/// The name of the Caddyfile a project's server runs, in its state directory.
const CADDYFILE: &str = "Caddyfile";

/// Whether a project runs a native Octane server: Octane on, in the Native
/// mode.
pub(crate) fn wants_native_octane(project: &Project) -> bool {
    project.mode == DevMode::Native && !project.server.is_compiled() && project.octane
}

/// The pair of loopback ports a project's native server was given, once
/// allocated.
fn octane_ports(project: &Project) -> Vec<u16> {
    [project.octane_port, project.octane_admin_port]
        .into_iter()
        .flatten()
        .collect()
}

/// Stops a project's native server and frees its ports from a leftover of
/// an app killed without its shutdown: what a project whose server must not
/// run goes through, entering its pod, removed, or Octane off.
pub(crate) async fn stop_native_octane(state: &AppState, project: &Project) {
    match paths::bin_dir().and_then(|bin_dir| {
        Ok((
            bin_dir,
            paths::native_octane_dir(&project.id)?.join(CADDYFILE),
        ))
    }) {
        Ok((bin_dir, caddyfile)) => {
            state
                .projects
                .native_octane
                .stop_and_free(&project.id, &octane_ports(project), &bin_dir, &caddyfile)
                .await;
        }
        Err(e) => {
            log::warn!(
                "[Octane] Runtimes unlocated, the ports of {} stay: {e}",
                project.name
            );
            state.projects.native_octane.stop(&project.id).await;
        }
    }
}

mod launch;
mod requirements;
mod restart;
mod startup;
use launch::start_native_octane;
pub(crate) use launch::{
    ensure_fpm, fall_back_to_fpm, follow_project_ports, reload_native_octane, render_project_again,
};
pub(crate) use requirements::{
    FrankenphpNeed, lock_line_with_frankenphp, lock_with_frankenphp, prepare_frankenphp,
};
pub(crate) use restart::{
    native_octane_on_version, restart_default_version_native_octane,
    restart_projects_native_octane, restart_version_native_octane,
};
pub(crate) use startup::{
    FailedStart, frankenphp_ready, launch_native_octane, start_all_native_octane,
    start_deferred_native_octane,
};

/// The PHP version a native project runs on, its own or the default one.
pub(crate) async fn project_php_version(
    state: &AppState,
    project: &Project,
) -> ServiceResult<String> {
    resolved_version(&state.db, &project.php_version).await
}

/// A PHP version as the app runs it: the `default` sentinel is the
/// current default version.
async fn resolved_version(pool: &sqlx::SqlitePool, version: &str) -> ServiceResult<String> {
    if version == VERSION_DEFAULT {
        php_repo::get_default_php_version(pool).await
    } else {
        Ok(version.to_string())
    }
}

/// Brings a project's server in line with its row: started when it should
/// run and does not, stopped and forgotten when it should not. A server
/// that exited stays shown until a gesture starts it again: this never
/// restarts it on its own.
pub(crate) async fn reconcile_native_octane(
    state: &AppState,
    project_id: &str,
) -> ServiceResult<()> {
    let project = state
        .projects
        .service
        .get_project(project_id)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    if !wants_native_octane(&project) {
        stop_native_octane(state, &project).await;
        return Ok(());
    }
    match state.projects.native_octane.state(project_id) {
        NativeOctaneState::Stopped => start_native_octane(state, &project).await,
        _ => Ok(()),
    }
}

/// Stops a project's server and starts it again on its current row: the
/// gesture of the project page, and a change of its PHP version.
pub(crate) async fn restart_native_octane(state: &AppState, project_id: &str) -> ServiceResult<()> {
    state.projects.native_octane.stop(project_id).await;
    reconcile_native_octane(state, project_id).await
}

/// What the project page shows of a project's native Octane server.
#[tauri::command]
pub async fn get_native_octane_state(
    id: String,
    state: State<'_, AppState>,
) -> Result<NativeOctaneState> {
    let project = state.projects.service.get_project(&id).await?;
    if !wants_native_octane(&project) {
        return Ok(NativeOctaneState::Off);
    }
    Ok(state.projects.native_octane.state(&id))
}

/// Starts a project's native Octane server again, the gesture of its page
/// after it exited or never started, then renders the project to it. Under
/// the mode switch lock, as every gesture that moves a project's server,
/// with the FrankenPHP of the version its row names under the lock
/// installed outside it (ADR 0028).
#[tauri::command]
pub async fn restart_native_octane_server(
    id: String,
    state: State<'_, AppState>,
) -> Result<NativeOctaneState> {
    let _mode_guard = lock_with_frankenphp(&state, FrankenphpNeed::Server(&id)).await?;
    let restarted = restart_native_octane(&state, &id).await;
    caddy::reconcile_and_reload_project(&state.db, &id, state.caddy.running.clone()).await?;
    restarted?;
    state.clear_project_reconciliation_error(&id).await;
    Ok(state.projects.native_octane.state(&id))
}

#[cfg(test)]
mod tests;

#[cfg(all(test, windows))]
#[path = "native_octane_windows_bench_tests.rs"]
mod windows_bench_tests;
