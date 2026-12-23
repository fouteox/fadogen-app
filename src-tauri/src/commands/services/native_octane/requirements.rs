use super::*;

/// Installs the FrankenPHP of a PHP version, the `default` sentinel
/// included, ahead of the mode lock: the download is the slow part of a
/// first start, and neither a gesture nor the pods of a launch must wait
/// behind it (ADR 0028).
pub(crate) async fn prepare_frankenphp(state: &AppState, version: &str) -> ServiceResult<()> {
    let version = resolved_version(&state.db, version).await?;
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
    /// A runtime update only concerns projects still on that line.
    UpdatedLine { id: &'a str, version: &'a str },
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
            if project.mode == DevMode::Native && !project.server.is_compiled() {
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
        FrankenphpNeed::UpdatedLine { id, version } => {
            let current = state.projects.service.get_project(id).await?;
            if wants_native_octane(&current) {
                let actual = project_php_version(state, &current).await?;
                if paths::version_short(&actual) == paths::version_short(version) {
                    return Ok(vec![actual]);
                }
            }
            Vec::new()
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
        let version = resolved_version(&state.db, &version).await?;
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
    lock_prepared(state, need, || state.mode_switch_lock.lock()).await
}

async fn lock_prepared<G, F: Future<Output = G>>(
    state: &AppState,
    need: FrankenphpNeed<'_>,
    acquire: impl Fn() -> F,
) -> Result<G> {
    let mut installed = std::collections::HashSet::new();
    loop {
        let guard = acquire().await;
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
    lock_prepared(state, need, || async {
        let line = state.php.native_line_gate.write().await;
        let guard = state.mode_switch_lock.lock().await;
        (line, guard)
    })
    .await
}

/// Whether a native project on the default PHP version runs its own Octane
/// server, which a change of that default moves.
async fn default_version_runs_native_octane(state: &AppState) -> Result<bool> {
    Ok(state
        .projects
        .service
        .list_projects()
        .await?
        .iter()
        .any(|project| project.php_version == VERSION_DEFAULT && wants_native_octane(project)))
}
