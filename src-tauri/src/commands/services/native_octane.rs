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
    project.mode == DevMode::Native && project.octane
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

/// The PHP version a native project runs on, its own or the default one.
async fn project_php_version(state: &AppState, project: &Project) -> ServiceResult<String> {
    if project.php_version == VERSION_DEFAULT {
        php_repo::get_default_php_version(&state.db).await
    } else {
        Ok(project.php_version.clone())
    }
}

/// The launch of a project's server: the paths of its version, and its
/// ports, allocated at the first native start and kept for life.
async fn native_octane_launch(state: &AppState, project: &Project) -> ServiceResult<OctaneLaunch> {
    let version = project_php_version(state, project).await?;
    let (port, admin_port) =
        ensure_octane_ports(&SqliteProjectRepository::new(state.db.clone()), &project.id)
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let state_dir = paths::native_octane_dir(&project.id)?;
    Ok(OctaneLaunch {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        project_path: PathBuf::from(&project.path),
        php_binary: paths::php_binary_path(&version, "cli")?,
        php_config_dir: paths::php_config_dir(&version)?,
        frankenphp_dir: paths::frankenphp_dir(&version)?,
        caddyfile: state_dir.join(CADDYFILE),
        state_dir,
        port,
        admin_port,
        bin_dir: paths::bin_dir()?,
    })
}

/// A PHP version as the app runs it: the `default` sentinel is the
/// current default version.
async fn resolved_version(state: &AppState, version: &str) -> ServiceResult<String> {
    if version == VERSION_DEFAULT {
        php_repo::get_default_php_version(&state.db).await
    } else {
        Ok(version.to_string())
    }
}

/// Installs the FrankenPHP of a PHP version, the `default` sentinel
/// included, ahead of the mode lock: the download is the slow part of a
/// first start, and neither a gesture nor the pods of a launch must wait
/// behind it (ADR 0028).
pub(crate) async fn prepare_frankenphp(state: &AppState, version: &str) -> ServiceResult<()> {
    let version = resolved_version(state, version).await?;
    crate::domain::services::php::frankenphp::ensure(&state.emitter, &version).await?;
    Ok(())
}

/// The FrankenPHP a gesture needs, read under the mode lock.
#[derive(Clone, Copy, Debug)]
pub(crate) enum FrankenphpNeed<'a> {
    /// The one of the version the project of this id runs on, when the
    /// project is native: Octane turned on.
    Project(&'a str),
    /// The one of this version, when a native project on the default runs
    /// its own Octane server: a change of the default.
    NewDefault(&'a str),
    /// The one of the version the project of this id runs its native
    /// Octane server on, when it runs one: a start from the project page.
    Server(&'a str),
    /// The one of `version`, when the project of this id runs a native
    /// Octane server: a change of the project's PHP version.
    ProjectVersion { id: &'a str, version: &'a str },
    /// The one of the version the native Octane servers on this version
    /// move to once it is removed, the default or its successor: a removal
    /// of a PHP version.
    Removal(&'a str),
}

/// The PHP versions whose FrankenPHP `need` names now, the `default`
/// sentinel included.
async fn needed_versions(state: &AppState, need: FrankenphpNeed<'_>) -> Result<Vec<String>> {
    Ok(match need {
        FrankenphpNeed::Project(id) => {
            let project = state.projects.service.get_project(id).await?;
            if project.mode == DevMode::Native {
                vec![project.php_version]
            } else {
                Vec::new()
            }
        }
        FrankenphpNeed::NewDefault(version) => {
            if default_version_runs_native_octane(state).await? {
                vec![version.to_string()]
            } else {
                Vec::new()
            }
        }
        FrankenphpNeed::Server(id) => {
            let project = state.projects.service.get_project(id).await?;
            if wants_native_octane(&project) {
                vec![project.php_version]
            } else {
                Vec::new()
            }
        }
        FrankenphpNeed::ProjectVersion { id, version } => {
            if wants_native_octane(&state.projects.service.get_project(id).await?) {
                vec![version.to_string()]
            } else {
                Vec::new()
            }
        }
        FrankenphpNeed::Removal(version) => {
            if native_octane_on_version(state, version).await?.is_empty() {
                Vec::new()
            } else if php_repo::get_default_php_version(&state.db).await? == version {
                state
                    .php
                    .service
                    .removal_successor(version)
                    .await?
                    .into_iter()
                    .collect()
            } else {
                vec![VERSION_DEFAULT.to_string()]
            }
        }
    })
}

/// The FrankenPHP that `need` names now and that is not installed, less the
/// versions a previous round installed.
async fn missing_frankenphp(
    state: &AppState,
    need: FrankenphpNeed<'_>,
    installed: &std::collections::HashSet<String>,
) -> Result<Vec<String>> {
    let mut missing = Vec::new();
    for version in needed_versions(state, need).await? {
        let version = resolved_version(state, &version).await?;
        if !crate::domain::services::php::frankenphp::is_installed(&version)
            && !installed.contains(&version)
            && !missing.contains(&version)
        {
            missing.push(version);
        }
    }
    Ok(missing)
}

/// Installs `missing` outside every lock, recording each version in
/// `installed`. The first that cannot be installed refuses the gesture.
async fn install_frankenphp(
    state: &AppState,
    missing: Vec<String>,
    installed: &mut std::collections::HashSet<String>,
) -> Result<()> {
    for version in missing {
        prepare_frankenphp(state, &version).await?;
        installed.insert(version);
    }
    Ok(())
}

/// Takes the mode switch lock once the FrankenPHP that `need` names under
/// it is installed. A missing one is installed outside the lock, then the
/// lock is taken again and the need read again: a gesture that changed it
/// in between costs another round, not a download that holds every mode
/// and Octane gesture behind it (ADR 0028). Each version is installed once,
/// so the rounds end, and one still missing after its round is left to the
/// start under the lock. A FrankenPHP that cannot be installed refuses the
/// caller's gesture before it persists anything.
pub(crate) async fn lock_with_frankenphp<'a>(
    state: &'a AppState,
    need: FrankenphpNeed<'_>,
) -> Result<tokio::sync::MutexGuard<'a, ()>> {
    let mut installed = std::collections::HashSet::new();
    loop {
        let guard = state.mode_switch_lock.lock().await;
        let missing = missing_frankenphp(state, need, &installed).await?;
        if missing.is_empty() {
            return Ok(guard);
        }
        drop(guard);
        install_frankenphp(state, missing, &mut installed).await?;
    }
}

/// [`lock_with_frankenphp`] for a gesture that also holds the native line
/// gate, taken before the mode lock as every such gesture takes it: a PHP
/// version change of a project, and a PHP removal. A missing FrankenPHP
/// drops both for its download.
pub(crate) async fn lock_line_with_frankenphp<'a>(
    state: &'a AppState,
    need: FrankenphpNeed<'_>,
) -> Result<(
    tokio::sync::RwLockWriteGuard<'a, ()>,
    tokio::sync::MutexGuard<'a, ()>,
)> {
    let mut installed = std::collections::HashSet::new();
    loop {
        let line = state.php.native_line_gate.write().await;
        let guard = state.mode_switch_lock.lock().await;
        let missing = missing_frankenphp(state, need, &installed).await?;
        if missing.is_empty() {
            return Ok((line, guard));
        }
        drop(guard);
        drop(line);
        install_frankenphp(state, missing, &mut installed).await?;
    }
}

/// Whether a native project on the default PHP version runs its own Octane
/// server, which a change of that default moves.
pub(crate) async fn default_version_runs_native_octane(state: &AppState) -> Result<bool> {
    Ok(state
        .projects
        .service
        .list_projects()
        .await?
        .iter()
        .any(|project| project.php_version == VERSION_DEFAULT && wants_native_octane(project)))
}

/// [`prepare_frankenphp`] for the version a native project runs on.
/// Nothing to do for a project in the Container mode.
pub(crate) async fn prepare_native_octane(
    state: &AppState,
    project: &Project,
) -> ServiceResult<()> {
    if project.mode != DevMode::Native {
        return Ok(());
    }
    prepare_frankenphp(state, &project.php_version).await
}

/// Starts a project's server: the FrankenPHP of its version installed on
/// demand, the Caddyfile rendered from the stub of its Octane, then the
/// server, once it listens on both its ports. The Proxy local and a running
/// tunnel follow a pair this start drew, once the server listens on it.
/// When another program took a port of the pair since its allocation, the
/// project trades the pair for a free one: a route left on that port would
/// reach the other program. A server that does not start gives its pair
/// back, and the project is served by its PHP-FPM until a start draws a
/// pair again (ADR 0028).
async fn start_native_octane(state: &AppState, project: &Project) -> ServiceResult<()> {
    match start_on_a_pair(state, project).await {
        Ok(drawn) => {
            if drawn {
                follow_project_ports(state, &project.id).await;
            }
            Ok(())
        }
        Err(failure) => {
            fall_back_to_fpm(state, project).await;
            Err(failure)
        }
    }
}

/// Starts a project's server on the pair its row holds, on a pair drawn
/// when it holds none, or on a new one when another program took a port of
/// it. Returns whether the server listens on a pair this start drew.
async fn start_on_a_pair(state: &AppState, project: &Project) -> ServiceResult<bool> {
    let version = project_php_version(state, project).await?;
    crate::domain::services::php::frankenphp::ensure(&state.emitter, &version).await?;
    let drawn = project.octane_port.is_none() || project.octane_admin_port.is_none();
    let launch = native_octane_launch(state, project).await?;
    let pair = (launch.port, launch.admin_port);
    match start_on_its_ports(state, project, launch).await {
        Ok(()) => Ok(drawn),
        Err(
            ServiceError::PortInUse { port, process_info }
            | ServiceError::PortPublished {
                port, process_info, ..
            }
            | ServiceError::PortManaged {
                port, process_info, ..
            },
        ) => {
            log::warn!(
                "[Octane] Port {port} of {} is held by {process_info}: the server takes another pair",
                project.name
            );
            release_pair(state, project, pair).await?;
            let launch = native_octane_launch(state, project).await?;
            start_on_its_ports(state, project, launch).await?;
            Ok(true)
        }
        Err(failure) => Err(failure),
    }
}

/// Gives back the pair of a project whose server did not start, then
/// renders the project to the PHP-FPM of its version, started first, on the
/// Proxy local and a running tunnel: no route is left on a port no server
/// of the project listens on. Each failure is logged, the failure of the
/// start being the one the caller reports.
pub(crate) async fn fall_back_to_fpm(state: &AppState, project: &Project) {
    match state.projects.service.get_project(&project.id).await {
        Ok(current) => {
            if let (Some(port), Some(admin_port)) = (current.octane_port, current.octane_admin_port)
                && let Err(e) = release_pair(state, project, (port, admin_port)).await
            {
                log::warn!(
                    "[Octane] The pair of {} that no server listens on stays in its row: {e}",
                    project.name
                );
            }
        }
        Err(e) => log::warn!(
            "[Octane] The row of {} was not read again: {e}",
            project.name
        ),
    }
    if let Err(e) = ensure_fpm(state, project).await {
        log::warn!(
            "[Octane] The PHP-FPM of {} did not start: {e}",
            project.name
        );
    }
    follow_project_ports(state, &project.id).await;
}

/// Clears a project's pair from its row, when the row still holds it.
async fn release_pair(state: &AppState, project: &Project, pair: (u16, u16)) -> ServiceResult<()> {
    SqliteProjectRepository::new(state.db.clone())
        .release_octane_ports(&project.id, pair.0, pair.1)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))
}

/// Starts the PHP-FPM of the version a native project runs on, its own or
/// the default one, when it does not run yet: what serves the project once
/// it leaves its Octane server.
pub(crate) async fn ensure_fpm(state: &AppState, project: &Project) -> ServiceResult<()> {
    let version = project_php_version(state, project).await?;
    crate::domain::services::php::start_fpm_internal(&version, state.php.running_fpm.clone()).await
}

/// Writes the Caddyfile of a launch and starts its server.
async fn start_on_its_ports(
    state: &AppState,
    project: &Project,
    launch: OctaneLaunch,
) -> ServiceResult<()> {
    native_octane::write_caddyfile(
        Path::new(&project.path),
        &crate::domain::services::php::frankenphp::extension_dir(&launch.frankenphp_dir),
        &launch.caddyfile,
    )?;
    state.projects.native_octane.start(launch).await
}

/// Renders a project again from the pair its row holds now, on the Proxy
/// local and on a running tunnel. A failure is logged: the next rendering
/// of the project reads the same row.
pub(crate) async fn follow_project_ports(state: &AppState, project_id: &str) {
    if let Err(e) =
        caddy::reconcile_and_reload_project(&state.db, project_id, state.caddy.running.clone())
            .await
    {
        log::warn!("[Projects] The Proxy local did not follow the ports of {project_id}: {e}");
    }
    let tunneled = match state.projects.service.get_project(project_id).await {
        Ok(project) => {
            crate::commands::services::cloudflared::refresh_project_tunnel(state, &project).await
        }
        Err(e) => Err(e.into()),
    };
    if let Err(e) = tunneled {
        log::warn!("[Projects] A running tunnel did not follow the ports of {project_id}: {e}");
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

/// Starts again the server of every native project that runs on `version`,
/// its own or the default one, once that PHP's runtime or configuration
/// changed: a running server keeps what it loaded until its next start
/// (ADR 0028). Takes the mode switch lock for each project, with the
/// FrankenPHP of its version installed outside it, and reads the project's
/// version again under it. A failure is recorded under its project, and the
/// next one goes on.
pub(crate) async fn restart_version_native_octane(state: &AppState, version: &str) {
    let projects = match state.projects.service.list_projects().await {
        Ok(projects) => projects,
        Err(e) => {
            log::warn!("[Octane] Projects not listed, no native Octane server restarted: {e}");
            return;
        }
    };
    let short = paths::version_short(version);
    for project in projects
        .iter()
        .filter(|project| wants_native_octane(project))
    {
        // A project on another version needs nothing installed for it.
        if !project_php_version(state, project)
            .await
            .is_ok_and(|runs_on| paths::version_short(&runs_on) == short)
        {
            continue;
        }
        let _mode_guard =
            match lock_with_frankenphp(state, FrankenphpNeed::Server(&project.id)).await {
                Ok(guard) => guard,
                Err(failure) => {
                    log::error!(
                        "[Octane] The server of {} did not start again on PHP {version}: {failure}",
                        project.name
                    );
                    state
                        .record_project_reconciliation_error(&project.id, &failure)
                        .await;
                    continue;
                }
            };
        match project_php_version(state, project).await {
            Ok(runs_on) if paths::version_short(&runs_on) == short => {}
            Ok(_) => continue,
            Err(e) => {
                log::warn!("[Octane] PHP version of {} unread: {e}", project.name);
                continue;
            }
        }
        if let Err(failure) = restart_native_octane(state, &project.id).await {
            log::error!(
                "[Octane] The server of {} did not start again on PHP {version}: {failure}",
                project.name
            );
            state
                .record_project_reconciliation_error(&project.id, &failure.into())
                .await;
        }
    }
}

/// The native projects whose Octane server runs on `version`, their own or
/// the default one.
pub(crate) async fn native_octane_on_version(
    state: &AppState,
    version: &str,
) -> Result<Vec<String>> {
    let short = paths::version_short(version);
    let mut ids = Vec::new();
    for project in state.projects.service.list_projects().await? {
        if wants_native_octane(&project)
            && paths::version_short(&project_php_version(state, &project).await?) == short
        {
            ids.push(project.id);
        }
    }
    Ok(ids)
}

/// Starts again the servers of `project_ids` on their current rows, each
/// under the mode switch lock with the FrankenPHP of its version installed
/// outside it: the projects a removed PHP version moved to another one. A
/// failure is recorded under its project, and the next one goes on.
pub(crate) async fn restart_projects_native_octane(state: &AppState, project_ids: &[String]) {
    for project_id in project_ids {
        let _mode_guard = match lock_with_frankenphp(state, FrankenphpNeed::Server(project_id))
            .await
        {
            Ok(guard) => guard,
            Err(failure) => {
                log::error!("[Octane] The server of {project_id} did not start again: {failure}");
                state
                    .record_project_reconciliation_error(project_id, &failure)
                    .await;
                continue;
            }
        };
        if let Err(failure) = restart_native_octane(state, project_id).await {
            log::error!("[Octane] The server of {project_id} did not start again: {failure}");
            state
                .record_project_reconciliation_error(project_id, &failure.into())
                .await;
        }
    }
}

/// Starts again the server of every native project on the default PHP
/// version, once that default changed: a server runs on the PHP and the
/// FrankenPHP of its version. Run under the mode switch lock the caller
/// holds. A failure is recorded under its project, and the next one goes on.
pub(crate) async fn restart_default_version_native_octane(state: &AppState) {
    let projects = match state.projects.service.list_projects().await {
        Ok(projects) => projects,
        Err(e) => {
            log::warn!("[Octane] Projects not listed, no native Octane server restarted: {e}");
            return;
        }
    };
    for project in projects
        .iter()
        .filter(|project| project.php_version == VERSION_DEFAULT && wants_native_octane(project))
    {
        if let Err(failure) = restart_native_octane(state, &project.id).await {
            log::error!(
                "[Octane] The server of {} did not start on the new default PHP: {failure}",
                project.name
            );
            state
                .record_project_reconciliation_error(&project.id, &failure.into())
                .await;
        }
    }
}

/// Reloads the workers of a project's native server gracefully, with the
/// server's own environment: what the watcher drives on saves (ADR 0018).
pub(crate) async fn reload_native_octane(
    pool: &sqlx::SqlitePool,
    project_id: &str,
) -> ServiceResult<()> {
    let project = SqliteProjectRepository::new(pool.clone())
        .get_by_id(project_id)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let version = if project.php_version == VERSION_DEFAULT {
        php_repo::get_default_php_version(pool).await?
    } else {
        project.php_version.clone()
    };
    let state_dir = paths::native_octane_dir(&project.id)?;
    let launch = OctaneLaunch {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        project_path: PathBuf::from(&project.path),
        php_binary: paths::php_binary_path(&version, "cli")?,
        php_config_dir: paths::php_config_dir(&version)?,
        frankenphp_dir: paths::frankenphp_dir(&version)?,
        caddyfile: state_dir.join(CADDYFILE),
        state_dir,
        port: project.octane_port.unwrap_or_default(),
        admin_port: project.octane_admin_port.unwrap_or_default(),
        bin_dir: paths::bin_dir()?,
    };
    let output = launch
        .reload_command(std::env::var_os("PATH").as_deref())?
        .output()
        .await
        .map_err(crate::infra::error::InfraError::Io)?;
    if output.status.success() {
        return Ok(());
    }
    // Artisan prints its own errors on stdout, PHP its fatal ones on stderr.
    let printed = [&output.stderr, &output.stdout]
        .into_iter()
        .map(|stream| String::from_utf8_lossy(stream).trim().to_string())
        .find(|text| !text.is_empty())
        .unwrap_or_else(|| output.status.to_string());
    Err(ServiceError::InitFailed(format!(
        "octane:reload of {} failed: {printed}",
        project.name
    )))
}

/// What the project page shows of a project's native Octane server.
#[tauri::command]
#[specta::specta]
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
#[specta::specta]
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
mod tests {
    use super::*;
    use crate::domain::projects::model::CreateProjectRequest;
    use crate::shared::event_emitter::EventEmitter;
    use sqlx::SqlitePool;
    use std::sync::Arc;

    #[sqlx::test]
    async fn a_server_that_does_not_start_turns_octane_off_only_for_a_new_project(
        pool: SqlitePool,
    ) {
        if paths::app_data_dir().is_err() {
            paths::init_test_app_data_dir(tempfile::tempdir().expect("app data").keep());
        }
        let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
        let state = AppState::new(pool, emitter);
        let repo = SqliteProjectRepository::new(state.db.clone());
        for (name, failed, octane) in [
            ("born", FailedStart::TurnsOctaneOff, false),
            ("launched", FailedStart::KeepsOctane, true),
        ] {
            // A native project with Octane on and its pair of ports, on the
            // default PHP version of an app that has none: its server
            // cannot start, offline.
            let tree = tempfile::tempdir().expect("project tree");
            let project = repo
                .create(
                    CreateProjectRequest {
                        name: name.into(),
                        path: tree.path().display().to_string(),
                        watched_directory_id: None,
                        mode: DevMode::Native,
                        container_born_on: false,
                        octane: true,
                    },
                    &format!("https://{name}.dev.localhost"),
                    VERSION_DEFAULT,
                )
                .await
                .expect("create project");
            ensure_octane_ports(&repo, &project.id)
                .await
                .expect("ports");
            launch_native_octane(&state, &project, failed).await;
            let after = state
                .projects
                .service
                .get_project(&project.id)
                .await
                .expect("project");
            // The pair is given back either way: the Proxy local renders the
            // project to its PHP-FPM, Octane off or on.
            assert_eq!(after.octane, octane, "{failed:?}");
            assert_eq!(
                (after.octane_port, after.octane_admin_port),
                (None, None),
                "{failed:?}"
            );
            assert!(
                state
                    .project_reconciliation_errors
                    .read()
                    .await
                    .contains_key(&project.id),
                "{failed:?} records the failure under the project"
            );
        }
    }

    #[sqlx::test]
    async fn the_frankenphp_a_gesture_needs_is_read_under_the_lock_and_installed_outside(
        pool: SqlitePool,
    ) {
        if paths::app_data_dir().is_err() {
            paths::init_test_app_data_dir(tempfile::tempdir().expect("app data").keep());
        }
        let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
        let state = AppState::new(pool, emitter);
        let repo = SqliteProjectRepository::new(state.db.clone());

        // A FrankenPHP already installed: the lock is taken at once, and held.
        let installed = repo
            .create(
                CreateProjectRequest {
                    name: "installed".into(),
                    path: tempfile::tempdir()
                        .expect("tree")
                        .keep()
                        .display()
                        .to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Native,
                    container_born_on: false,
                    octane: true,
                },
                "https://installed.dev.localhost",
                "9.91",
            )
            .await
            .expect("create project");
        let binary = crate::domain::services::php::frankenphp::binary_path("9.91").expect("path");
        std::fs::create_dir_all(binary.parent().expect("directory")).expect("directory");
        std::fs::write(&binary, b"").expect("binary");
        let guard = lock_with_frankenphp(&state, FrankenphpNeed::Project(&installed.id))
            .await
            .expect("installed");
        assert!(state.mode_switch_lock.try_lock().is_err());
        drop(guard);

        // A missing one is installed outside the lock: one that cannot be
        // refuses the gesture, and the lock is free again.
        let missing = repo
            .create(
                CreateProjectRequest {
                    name: "missing".into(),
                    path: tempfile::tempdir()
                        .expect("tree")
                        .keep()
                        .display()
                        .to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Native,
                    container_born_on: false,
                    octane: false,
                },
                "https://missing.dev.localhost",
                "9.92",
            )
            .await
            .expect("create project");
        assert!(
            lock_with_frankenphp(&state, FrankenphpNeed::Project(&missing.id))
                .await
                .is_err()
        );
        assert!(state.mode_switch_lock.try_lock().is_ok());

        // A new default is needed only once a native project on the default
        // runs Octane, read when the lock is taken.
        let on_default = repo
            .create(
                CreateProjectRequest {
                    name: "default".into(),
                    path: tempfile::tempdir()
                        .expect("tree")
                        .keep()
                        .display()
                        .to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Native,
                    container_born_on: false,
                    octane: false,
                },
                "https://default.dev.localhost",
                VERSION_DEFAULT,
            )
            .await
            .expect("create project");
        drop(
            lock_with_frankenphp(&state, FrankenphpNeed::NewDefault("9.93"))
                .await
                .expect("no server on the default"),
        );
        repo.set_octane(&on_default.id, true)
            .await
            .expect("set octane");
        assert!(
            lock_with_frankenphp(&state, FrankenphpNeed::NewDefault("9.93"))
                .await
                .is_err()
        );
    }

    #[cfg(unix)]
    #[sqlx::test]
    async fn changing_php_after_selection_keeps_the_new_servers_ports(pool: SqlitePool) {
        let state = test_state(pool);
        let repo = SqliteProjectRepository::new(state.db.clone());
        let project = project_on_a_fake_php(&repo, "moved", "9.89", "exit 3").await;
        repo.update_php_version(&project.id, "9.88").await.unwrap();
        let candidates = native_octane_on_version(&state, "9.88").await.unwrap();
        assert_eq!(candidates, [project.id.clone()]);

        // The project moved to another installed line after the update selected it.
        repo.update_php_version(&project.id, "9.89").await.unwrap();
        let (port, admin) = ensure_octane_ports(&repo, &project.id).await.unwrap();
        restart_candidates(&state, &candidates, Some("9.88")).await;
        let current = repo.get_by_id(&project.id).await.unwrap();
        assert_eq!((current.octane_port,current.octane_admin_port),(Some(port),Some(admin)));
        assert!(!state.project_reconciliation_errors.read().await.contains_key(&project.id));
    }
    /// A native project with Octane on, on PHP `version`, whose FrankenPHP
    /// is installed, whose tree holds an Octane stub, and whose `php` is a
    /// shell script running `script`.
    #[cfg(unix)]
    async fn project_on_a_fake_php(
        repo: &SqliteProjectRepository,
        name: &str,
        version: &str,
        script: &str,
    ) -> Project {
        use std::os::unix::fs::PermissionsExt;
        let frankenphp = crate::domain::services::php::frankenphp::binary_path(version)
            .expect("frankenphp path");
        let directory = frankenphp.parent().expect("frankenphp directory");
        std::fs::create_dir_all(directory.join("extensions")).expect("frankenphp directory");
        std::fs::write(&frankenphp, b"").expect("frankenphp");
        std::fs::write(directory.join(".archive-sha256"), b"0").expect("marker");
        let php = paths::php_binary_path(version, "cli").expect("php path");
        std::fs::create_dir_all(php.parent().expect("php directory")).expect("php directory");
        std::fs::write(&php, format!("#!/bin/sh\n{script}\n")).expect("php");
        std::fs::set_permissions(&php, std::fs::Permissions::from_mode(0o755)).expect("mode");
        let tree = tempfile::tempdir().expect("project tree").keep();
        let stub = tree.join(native_octane::OCTANE_STUB);
        std::fs::create_dir_all(stub.parent().expect("stub directory")).expect("stub directory");
        std::fs::write(
            &stub,
            "{\n\t{$CADDY_GLOBAL_OPTIONS}\n\n\tfrankenphp {\n\t}\n}\n",
        )
        .expect("stub");
        repo.create(
            CreateProjectRequest {
                name: name.into(),
                path: tree.display().to_string(),
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane: true,
            },
            &format!("https://{name}.dev.localhost"),
            version,
        )
        .await
        .expect("create project")
    }

    /// The server port of a project's row, held by this test process: a
    /// program that is not a server the app left.
    #[cfg(unix)]
    async fn hold_server_port(
        repo: &SqliteProjectRepository,
        id: &str,
    ) -> ((u16, u16), std::net::TcpListener) {
        // Reserve both sockets before publishing the pair. Only the server
        // remains occupied when the fixture hands control back to the test.
        let reserve = || {
            std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .expect("reserve a loopback port")
        };
        let held = reserve();
        let admin = reserve();
        let pair = (
            held.local_addr().expect("server address").port(),
            admin.local_addr().expect("admin address").port(),
        );
        assert!(
            repo.try_claim_octane_ports(id, pair.0, pair.1)
                .await
                .expect("claim the reserved pair")
        );
        (pair, held)
    }

    // The fake `php` is a shell script, made executable through the Unix
    // permissions: this test does not compile on Windows.
    #[cfg(unix)]
    #[sqlx::test]
    async fn a_traded_pair_is_published_only_once_a_server_listens_on_it(pool: SqlitePool) {
        if paths::app_data_dir().is_err() {
            paths::init_test_app_data_dir(tempfile::tempdir().expect("app data").keep());
        }
        let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
        let state = AppState::new(pool, emitter);
        let repo = SqliteProjectRepository::new(state.db.clone());

        // A server that does not start on the new pair gives it back: the
        // row holds no pair, so the project renders to its PHP-FPM and no
        // route reaches the program that took the old one.
        let failing = project_on_a_fake_php(&repo, "failing", "9.95", "exit 3").await;
        let (_, _held) = hold_server_port(&repo, &failing.id).await;
        let failing = state
            .projects
            .service
            .get_project(&failing.id)
            .await
            .expect("project");
        start_native_octane(&state, &failing)
            .await
            .expect_err("no server listens on the new pair");
        let after = state
            .projects
            .service
            .get_project(&failing.id)
            .await
            .expect("project");
        assert_eq!((after.octane_port, after.octane_admin_port), (None, None));
        assert!(after.octane, "Octane stays as the developer set it");

        // A server that listens on the new pair keeps it in the row.
        let listener = tempfile::tempdir()
            .expect("listener")
            .keep()
            .join("listen.py");
        std::fs::write(
            &listener,
            "import socket, sys, time\n\
             held = []\n\
             for argument in sys.argv[1:]:\n\
             \x20   for option in ('--port=', '--admin-port='):\n\
             \x20       if argument.startswith(option):\n\
             \x20           s = socket.socket()\n\
             \x20           s.bind(('127.0.0.1', int(argument[len(option):])))\n\
             \x20           s.listen()\n\
             \x20           held.append(s)\n\
             time.sleep(600)\n",
        )
        .expect("listener");
        let listening = project_on_a_fake_php(
            &repo,
            "listening",
            "9.96",
            &format!("exec python3 '{}' \"$@\"", listener.display()),
        )
        .await;
        let (taken, _held) = hold_server_port(&repo, &listening.id).await;
        let listening = state
            .projects
            .service
            .get_project(&listening.id)
            .await
            .expect("project");
        let started = start_native_octane(&state, &listening).await;
        let after = state
            .projects
            .service
            .get_project(&listening.id)
            .await
            .expect("project");
        state.projects.native_octane.stop(&listening.id).await;
        started.expect("the server listens on the new pair");
        let traded = (
            after.octane_port.expect("server port"),
            after.octane_admin_port.expect("admin port"),
        );
        assert_ne!(traded.0, taken.0);
        assert_ne!(traded.1, taken.0);
    }

    // The fake `php` is a shell script, made executable through the Unix
    // permissions: this test does not compile on Windows.
    #[cfg(unix)]
    #[sqlx::test]
    async fn a_restart_that_does_not_start_leaves_the_project_to_its_php_fpm(pool: SqlitePool) {
        if paths::app_data_dir().is_err() {
            paths::init_test_app_data_dir(tempfile::tempdir().expect("app data").keep());
        }
        let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
        let state = AppState::new(pool, emitter);
        let repo = SqliteProjectRepository::new(state.db.clone());
        // A server with its pair whose Octane stub went away: its restart,
        // after a change of its PHP version, cannot render its Caddyfile.
        let project = project_on_a_fake_php(&repo, "unstubbed", "9.98", "exit 3").await;
        ensure_octane_ports(&repo, &project.id)
            .await
            .expect("ports");
        std::fs::remove_file(Path::new(&project.path).join(native_octane::OCTANE_STUB))
            .expect("remove the stub");
        let failure = restart_native_octane(&state, &project.id)
            .await
            .expect_err("no Caddyfile, no server");
        assert!(
            matches!(failure, ServiceError::OctaneCaddyfileUnusable { .. }),
            "{failure:?}"
        );
        let after = state
            .projects
            .service
            .get_project(&project.id)
            .await
            .expect("project");
        assert!(after.octane, "Octane stays as the developer set it");
        assert_eq!((after.octane_port, after.octane_admin_port), (None, None));
    }

    // The fake `php` is a shell script, made executable through the Unix
    // permissions, and the fake PHP-FPM a `sleep`: this test does not compile
    // on Windows.
    #[cfg(unix)]
    #[sqlx::test]
    async fn the_servers_on_an_updated_php_start_again_when_its_php_fpm_cannot(pool: SqlitePool) {
        if paths::app_data_dir().is_err() {
            paths::init_test_app_data_dir(tempfile::tempdir().expect("app data").keep());
        }
        let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
        let state = AppState::new(pool, emitter);
        let repo = SqliteProjectRepository::new(state.db.clone());
        // A running PHP-FPM whose binary the update left unable to start,
        // and a server on the same version whose restart is seen through
        // its pair: a server that cannot render its Caddyfile gives it back.
        let child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("fake PHP-FPM");
        let pid = child.id();
        state.php.running_fpm.write().await.insert(
            paths::version_short("9.94"),
            crate::domain::services::php::model::RunningFpm { child, pid },
        );
        let project = project_on_a_fake_php(&repo, "updated", "9.94", "exit 3").await;
        ensure_octane_ports(&repo, &project.id)
            .await
            .expect("ports");
        std::fs::remove_file(Path::new(&project.path).join(native_octane::OCTANE_STUB))
            .expect("remove the stub");

        let failure =
            crate::commands::services::php::restart_on_version(&state, "9.94", "update").await;
        assert!(
            matches!(
                failure,
                Err(crate::error::AppError::Service(
                    ServiceError::VersionNotFound { .. }
                ))
            ),
            "the PHP-FPM failure is the one reported: {failure:?}"
        );
        let after = state
            .projects
            .service
            .get_project(&project.id)
            .await
            .expect("project");
        assert_eq!(
            (after.octane_port, after.octane_admin_port),
            (None, None),
            "the server was started again all the same"
        );
    }

    #[sqlx::test]
    async fn a_native_project_never_saves_a_php_version_that_is_not_installed(pool: SqlitePool) {
        if paths::app_data_dir().is_err() {
            paths::init_test_app_data_dir(tempfile::tempdir().expect("app data").keep());
        }
        let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
        let state = AppState::new(pool, emitter);
        // A version removed while the change waited outside the locks is
        // not on the host any more when they are taken again.
        let project = SqliteProjectRepository::new(state.db.clone())
            .create(
                CreateProjectRequest {
                    name: "moving".into(),
                    path: tempfile::tempdir()
                        .expect("tree")
                        .keep()
                        .display()
                        .to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Native,
                    container_born_on: false,
                    octane: false,
                },
                "https://moving.dev.localhost",
                VERSION_DEFAULT,
            )
            .await
            .expect("create project");
        let refused =
            crate::commands::projects::persist_php_version(&state, &project.id, "moving", "9.99")
                .await;
        assert!(
            matches!(
                refused,
                Err(crate::error::AppError::Service(
                    ServiceError::VersionNotFound { .. }
                ))
            ),
            "{refused:?}"
        );
        assert_eq!(
            state
                .projects
                .service
                .get_project(&project.id)
                .await
                .expect("project")
                .php_version,
            VERSION_DEFAULT
        );
    }

    #[sqlx::test]
    async fn octane_stays_on_when_the_php_fpm_that_would_serve_the_project_cannot_start(
        pool: SqlitePool,
    ) {
        if paths::app_data_dir().is_err() {
            paths::init_test_app_data_dir(tempfile::tempdir().expect("app data").keep());
        }
        let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
        let state = AppState::new(pool, emitter);
        let repo = SqliteProjectRepository::new(state.db.clone());
        // A native project with Octane on, on a PHP version whose FPM is not
        // installed.
        let project = repo
            .create(
                CreateProjectRequest {
                    name: "served".into(),
                    path: tempfile::tempdir()
                        .expect("tree")
                        .keep()
                        .display()
                        .to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Native,
                    container_born_on: false,
                    octane: true,
                },
                "https://served.dev.localhost",
                "9.97",
            )
            .await
            .expect("create project");
        crate::commands::projects::apply_project_octane(&state, &project.id, false)
            .await
            .expect_err("no PHP-FPM serves the project without its server");
        assert!(
            state
                .projects
                .service
                .get_project(&project.id)
                .await
                .expect("project")
                .octane
        );
    }
}

#[cfg(all(test, windows))]
#[path = "native_octane_windows_bench_tests.rs"]
mod windows_bench_tests;
