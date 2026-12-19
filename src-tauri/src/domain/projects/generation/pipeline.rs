use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events::ProjectGenerationProgress;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};

use super::model::{
    CreateLaravelProjectRequest, CreateSymfonyProjectRequest, Database, TestingFramework,
};
use super::process::{CommandRunner, GenerationTooling, SpawningCommands};
use super::steps::database::NativeDatabase;
use super::steps::{
    database, env_config, env_sync, git_init, js_deps, migrations, packages, post_install, proxies,
    scaffold, testing, vite,
};

type Result<T> = crate::domain::projects::error::Result<T>;

mod laravel;
mod symfony;
#[cfg(test)]
mod tests;

pub use laravel::LaravelPipeline;
pub use symfony::SymfonyPipeline;

/// Resolved ports for installed services, read from DB before pipeline starts.
/// Named `EnvServicePorts` to distinguish from `core::ports::ServicePorts`,
/// which carries the singleton ports alone for the Caddyfile.
#[derive(Debug, Clone)]
pub struct EnvServicePorts {
    pub db_port: Option<u16>,
    /// Full version of the installed database service the port belongs to
    /// (e.g. "11.4.2"). Doctrine's `serverVersion` URL option is derived
    /// from it; the Laravel split keys carry no version and ignore it.
    pub db_server_version: Option<String>,
    pub redis_port: Option<u16>,
    /// Port of the installed Typesense. `None` when it is not installed, and
    /// also when its configuration could not be read, `fetch_service_ports`
    /// logs that failure rather than raising it, so the `.env` falls back to
    /// the service's default port.
    pub typesense_port: Option<u16>,
    /// S3 port of the installed Garage, `None` under the same two conditions
    /// as `typesense_port`.
    pub garage_s3_port: Option<u16>,
    /// Whether the project's pod will carry Garage as a member, on a
    /// platform with no native build of it (ADR 0025): there is then no
    /// native Garage to create the bucket in, and the member's own
    /// initialization creates the one the `.env` names.
    pub garage_in_pod: bool,
}

/// Selects the installed database service the pre-pipeline plan targets:
/// the user's explicit outdated choice when one names this type (`Start`
/// keeps a specific installed service, `Install` targets the new major),
/// otherwise the highest installed major, the same service
/// [`super::prerequisites::build_pre_pipeline_plan`] starts. A plain
/// first-match would pick the oldest installed major and point the `.env`
/// at a service the plan never started.
pub(crate) fn select_database_service<'a>(
    services: &'a [crate::domain::services::datastore::model::ServiceVersion],
    service_type: crate::domain::services::datastore::model::ServiceType,
    choices: &super::model::OutdatedDatastoreChoices,
) -> Option<&'a crate::domain::services::datastore::model::ServiceVersion> {
    use super::model::DatastoreAction;

    let of_type = || services.iter().filter(|s| s.service_type == service_type);
    let chosen = choices
        .datastores
        .iter()
        .find(|d| d.service_type == service_type)
        .and_then(|choice| match &choice.action {
            DatastoreAction::Start { service_id } => of_type().find(|s| &s.id == service_id),
            DatastoreAction::Install { major } => of_type().find(|s| &s.major == major),
        });
    chosen.or_else(|| of_type().max_by_key(|s| s.major.parse::<u32>().unwrap_or(0)))
}

/// Resolves the DB and Redis ports from the installed datastore services, and
/// the shared singletons' ports from their own repositories.
/// `database` is the service type backing the requested database, `None` for
/// SQLite; `outdated_choices` carries the user's decisions on outdated
/// services so the resolution follows the service the plan actually targets.
pub async fn resolve_env_service_ports(
    db: &SqlitePool,
    database: Option<crate::domain::services::datastore::model::ServiceType>,
    outdated_choices: &super::model::OutdatedDatastoreChoices,
) -> EnvServicePorts {
    use crate::domain::services::core::ports::fetch_service_ports;
    use crate::domain::services::datastore::model::ServiceType;
    use crate::domain::services::datastore::repository as datastore_repo;

    let services = datastore_repo::get_all_services(db).await.ok();
    let singletons = fetch_service_ports(db).await;
    let db_service = database.and_then(|st| {
        select_database_service(services.as_ref()?, st, outdated_choices)
            .map(|s| (s.port, s.minor.clone()))
    });
    let redis_port = services.as_ref().and_then(|svcs| {
        svcs.iter()
            .find(|s| s.service_type == ServiceType::Redis || s.service_type == ServiceType::Valkey)
            .map(|s| s.port)
    });
    EnvServicePorts {
        db_port: db_service.as_ref().map(|(port, _)| *port),
        db_server_version: db_service.map(|(_, minor)| minor),
        redis_port,
        typesense_port: singletons.typesense,
        garage_s3_port: singletons.garage_s3,
        garage_in_pod: false,
    }
}

/// Emits a progress event for project generation.
/// `current_step` is 1-based, `total_steps` is the total number of steps.
pub fn emit_generation_progress(
    emitter: &EventEmitter,
    step: &str,
    current_step: u32,
    total_steps: u32,
) {
    let progress = if total_steps == 0 {
        0.0
    } else {
        f64::from(current_step - 1) / f64::from(total_steps) * 100.0
    };
    emitter.emit_serialized(
        events::PROJECT_GENERATION_PROGRESS,
        &ProjectGenerationProgress {
            step: step.to_string(),
            progress,
            current_step,
            total_steps,
        },
    );
}

/// Reserve the target atomically. A name check made before installing
/// prerequisites cannot establish ownership of a directory at cleanup time.
async fn run_steps<S: Copy, F: Future<Output = Result<()>>>(
    project_path: &Path,
    emitter: &EventEmitter,
    offset: u32,
    steps: Vec<S>,
    name: impl Fn(S) -> &'static str,
    run: impl Fn(S) -> F,
) -> Result<()> {
    use crate::domain::projects::error::ProjectError;
    use std::io::ErrorKind;

    if let Err(error) = tokio::fs::create_dir(project_path).await {
        return Err(match error.kind() {
            ErrorKind::AlreadyExists => {
                ProjectError::AlreadyExists(project_path.display().to_string())
            }
            _ => error.into(),
        });
    }

    let total = offset + steps.len() as u32;
    for (index, step) in steps.into_iter().enumerate() {
        emit_generation_progress(emitter, name(step), offset + index as u32 + 1, total);
        if let Err(error) = run(step).await {
            if let Err(cleanup) = tokio::fs::remove_dir_all(project_path).await
                && cleanup.kind() != ErrorKind::NotFound
            {
                log::warn!(
                    "[Generation] Could not clean up {}: {cleanup}",
                    project_path.display()
                );
            }
            return Err(error);
        }
    }
    emit_generation_progress(emitter, "complete", total + 1, total);
    Ok(())
}
