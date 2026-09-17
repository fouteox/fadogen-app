use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events::ProjectGenerationProgress;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};

use super::model::{
    CreateLaravelProjectRequest, CreateSymfonyProjectRequest, Database, TestingFramework,
};
use super::steps::database::NativeDatabase;
use super::steps::{
    database, env_config, env_sync, git_init, js_deps, migrations, packages, post_install, proxies,
    scaffold, testing, vite,
};

type Result<T> = crate::domain::projects::error::Result<T>;

/// A single pipeline step. The ordered list [`STEP_ORDER`] together with
/// [`Step::is_active`] is the one source of truth for which steps run, in what
/// order, and how many — both the progress count and the executor derive from
/// them, so they cannot drift out of sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    CreatingProject,
    PostInstall,
    InstallingJsDeps,
    ConfiguringEnvironment,
    CreatingDatabase,
    RunningMigrations,
    ConfiguringTests,
    InstallingPackages,
    ConfiguringProxies,
    SyncingEnv,
    InitializingGit,
}

/// Canonical execution order of all steps.
const STEP_ORDER: [Step; 11] = [
    Step::CreatingProject,
    Step::PostInstall,
    Step::InstallingJsDeps,
    Step::ConfiguringEnvironment,
    Step::CreatingDatabase,
    Step::RunningMigrations,
    Step::ConfiguringTests,
    Step::InstallingPackages,
    Step::ConfiguringProxies,
    Step::SyncingEnv,
    Step::InitializingGit,
];

impl Step {
    /// The i18n key emitted as the progress step identifier.
    fn name(self) -> &'static str {
        match self {
            Step::CreatingProject => "creatingProject",
            Step::PostInstall => "postInstall",
            Step::InstallingJsDeps => "installingJsDeps",
            Step::ConfiguringEnvironment => "configuringEnvironment",
            Step::CreatingDatabase => "creatingDatabase",
            Step::RunningMigrations => "runningMigrations",
            Step::ConfiguringTests => "configuringTests",
            Step::InstallingPackages => "installingPackages",
            Step::ConfiguringProxies => "configuringProxies",
            Step::SyncingEnv => "syncingEnv",
            Step::InitializingGit => "initializingGit",
        }
    }

    /// Whether this step runs for the given request.
    fn is_active(self, request: &CreateLaravelProjectRequest) -> bool {
        match self {
            Step::CreatingDatabase => request.database != Database::Sqlite,
            Step::ConfiguringTests => request.testing_framework == TestingFramework::Pest,
            Step::InstallingPackages => request.has_optional_packages(),
            _ => true,
        }
    }
}

/// Computes the active step names for the request, in execution order.
fn compute_active_steps(request: &CreateLaravelProjectRequest) -> Vec<&'static str> {
    STEP_ORDER
        .into_iter()
        .filter(|step| step.is_active(request))
        .map(Step::name)
        .collect()
}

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
    /// also when its configuration could not be read — `fetch_service_ports`
    /// logs that failure rather than raising it, so the `.env` falls back to
    /// the service's default port.
    pub typesense_port: Option<u16>,
    /// S3 port of the installed Garage, `None` under the same two conditions
    /// as `typesense_port`.
    pub garage_s3_port: Option<u16>,
}

/// Selects the installed database service the pre-pipeline plan targets:
/// the user's explicit outdated choice when one names this type (`Start`
/// keeps a specific installed service, `Install` targets the new major),
/// otherwise the highest installed major — the same service
/// [`super::prerequisites::build_pre_pipeline_plan`] starts. A plain
/// first-match would pick the oldest installed major and point the `.env`
/// at a service the plan never started.
fn select_database_service<'a>(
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

pub struct LaravelPipeline {
    request: CreateLaravelProjectRequest,
    emitter: EventEmitter,
    service_ports: EnvServicePorts,
    /// Offset for step numbering to account for pre-pipeline steps (bun, service installs, starts).
    step_offset: u32,
    /// The project's resolved `local_url`, used as the authoritative `APP_URL`.
    app_url: String,
    /// Container mode with a service-backed database: the pod member that
    /// will serve it is not running during generation, and the native
    /// datastores must stay stopped — `php artisan migrate` would fail and
    /// roll the whole creation back. SQLite migrates without any service
    /// and is never skipped (review of PR #63).
    skip_service_migrations: bool,
    /// The native database service observed running at the port the `.env`
    /// points at, when the project's database is service-backed and the app
    /// runs in Native mode. `None` keeps the creation step inert: in
    /// Container mode the pod bootstraps the database from the `.env`
    /// (ADR 0016), and an unobserved service must never be acted on.
    native_database: Option<NativeDatabase>,
}

impl LaravelPipeline {
    pub fn new(
        request: CreateLaravelProjectRequest,
        emitter: EventEmitter,
        service_ports: EnvServicePorts,
        step_offset: u32,
        app_url: String,
        skip_service_migrations: bool,
        native_database: Option<NativeDatabase>,
    ) -> Self {
        Self {
            request,
            emitter,
            service_ports,
            step_offset,
            app_url,
            skip_service_migrations,
            native_database,
        }
    }

    /// Computes the pipeline step count without constructing a full pipeline.
    pub fn step_count(request: &CreateLaravelProjectRequest) -> u32 {
        compute_active_steps(request).len() as u32
    }

    /// Runs all pipeline steps. On failure, cleans up the project directory.
    pub async fn run(&self, parent_dir: &Path) -> Result<PathBuf> {
        log::info!(
            "[Generation] Creating Laravel project '{}' (PHP {}, js_pm={:?}, scheduler={})",
            self.request.project_name,
            self.request.php_version,
            self.request.js_package_manager,
            self.request.task_scheduler,
        );
        let project_path = parent_dir.join(&self.request.project_name);

        match self.run_steps(parent_dir, &project_path).await {
            Ok(()) => Ok(project_path),
            Err(e) => {
                log::error!("[Generation] Pipeline failed: {e}");
                if project_path.exists() {
                    log::warn!(
                        "[Generation] Cleaning up failed project at {}",
                        project_path.display()
                    );
                    let _ = tokio::fs::remove_dir_all(&project_path).await;
                }
                Err(e)
            }
        }
    }

    async fn run_steps(&self, parent_dir: &Path, project_path: &Path) -> Result<()> {
        let active: Vec<Step> = STEP_ORDER
            .into_iter()
            .filter(|step| step.is_active(&self.request))
            .collect();
        let total = active.len() as u32;

        for (index, step) in active.iter().enumerate() {
            self.emit_progress(step.name(), index as u32, total);
            self.run_step(*step, parent_dir, project_path).await?;
        }

        self.emit_progress("complete", total, total);
        Ok(())
    }

    /// Executes a single step. This match is the only place the step→action
    /// mapping lives; order and activation come from [`STEP_ORDER`] / [`Step::is_active`].
    async fn run_step(&self, step: Step, parent_dir: &Path, project_path: &Path) -> Result<()> {
        match step {
            Step::CreatingProject => {
                scaffold::scaffold(&self.request, parent_dir, &self.emitter).await
            }
            Step::PostInstall => {
                post_install::post_install(&self.request, project_path, &self.emitter).await
            }
            Step::InstallingJsDeps => {
                js_deps::install_js_deps(&self.request, project_path, &self.emitter).await
            }
            Step::ConfiguringEnvironment => {
                env_config::configure_env(
                    &self.request,
                    &self.service_ports,
                    project_path,
                    &self.app_url,
                )
                .await?;
                vite::configure_https(
                    project_path,
                    &crate::infra::paths::server_cert_path()?,
                    &crate::infra::paths::server_key_path()?,
                )
                .await
            }
            Step::CreatingDatabase => {
                if let Some(target) = &self.native_database {
                    // The name matches the .env's DB_DATABASE by construction:
                    // both derive from the same app_url slug.
                    database::create_database(
                        target,
                        &env_config::database_name(&self.app_url),
                        &self.emitter,
                    )
                    .await
                } else {
                    // Container mode, or the native service was not observed
                    // running: no gesture on a state the pipeline has not
                    // observed — the pod (ADR 0016) or the user handles it.
                    log::info!(
                        "[Projects] Database creation skipped: no running native database service"
                    );
                    Ok(())
                }
            }
            Step::RunningMigrations => {
                if self.skip_service_migrations {
                    // The database lives in the pod, started only by the
                    // birth gesture after this pipeline: migrations are
                    // deferred to the user once the pod runs (review of
                    // PR #63).
                    log::info!(
                        "[Projects] Migrations skipped: the database is the pod's, not running yet"
                    );
                    Ok(())
                } else {
                    migrations::run_migrations(
                        &self.request.php_version,
                        project_path,
                        &self.emitter,
                    )
                    .await
                }
            }
            Step::ConfiguringTests => {
                testing::configure_testing(&self.request, project_path, &self.emitter).await
            }
            Step::InstallingPackages => {
                packages::install_packages(
                    &self.request,
                    &self.service_ports,
                    project_path,
                    &self.app_url,
                    &self.emitter,
                )
                .await
            }
            Step::ConfiguringProxies => proxies::configure_trusted_proxies(project_path).await,
            Step::SyncingEnv => env_sync::sync_env_example(project_path).await,
            Step::InitializingGit => git_init::git_init(project_path, &self.emitter).await,
        }
    }

    fn emit_progress(&self, step: &str, current: u32, total: u32) {
        emit_generation_progress(
            &self.emitter,
            step,
            self.step_offset + current + 1,
            self.step_offset + total,
        );
    }
}

/// A single Symfony pipeline step. Same one-source-of-truth pattern as the
/// Laravel [`Step`]: [`SYMFONY_STEP_ORDER`] + [`SymfonyStep::is_active`]
/// drive both the progress count and the executor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymfonyStep {
    CreatingProject,
    ConfiguringEnvironment,
    CreatingDatabase,
    ConfiguringProxies,
    InitializingGit,
}

/// Canonical execution order of the Symfony steps. No migrations step:
/// `doctrine:migrations` stays the developer's gesture in both modes
/// (parity with ADR 0016), and no env sync: Symfony's convention commits
/// the `.env` itself.
const SYMFONY_STEP_ORDER: [SymfonyStep; 5] = [
    SymfonyStep::CreatingProject,
    SymfonyStep::ConfiguringEnvironment,
    SymfonyStep::CreatingDatabase,
    SymfonyStep::ConfiguringProxies,
    SymfonyStep::InitializingGit,
];

impl SymfonyStep {
    /// The i18n key emitted as the progress step identifier (all shared with
    /// the Laravel pipeline, so the frontend labels need no addition).
    fn name(self) -> &'static str {
        match self {
            SymfonyStep::CreatingProject => "creatingProject",
            SymfonyStep::ConfiguringEnvironment => "configuringEnvironment",
            SymfonyStep::CreatingDatabase => "creatingDatabase",
            SymfonyStep::ConfiguringProxies => "configuringProxies",
            SymfonyStep::InitializingGit => "initializingGit",
        }
    }

    /// Whether this step runs for the given request.
    fn is_active(self, request: &CreateSymfonyProjectRequest) -> bool {
        match self {
            SymfonyStep::CreatingDatabase => request.database != Database::Sqlite,
            _ => true,
        }
    }
}

/// Computes the active Symfony step names for the request, in execution order.
fn compute_symfony_active_steps(request: &CreateSymfonyProjectRequest) -> Vec<&'static str> {
    SYMFONY_STEP_ORDER
        .into_iter()
        .filter(|step| step.is_active(request))
        .map(SymfonyStep::name)
        .collect()
}

pub struct SymfonyPipeline {
    request: CreateSymfonyProjectRequest,
    emitter: EventEmitter,
    service_ports: EnvServicePorts,
    /// Offset for step numbering to account for pre-pipeline steps (service installs, starts).
    step_offset: u32,
    /// The project's resolved `local_url`; its hostname slug names the database.
    app_url: String,
    /// Same fail-closed contract as [`LaravelPipeline::native_database`]:
    /// `None` keeps the creation step inert — in Container mode the pod
    /// bootstraps the database from the `.env` (ADR 0016).
    native_database: Option<NativeDatabase>,
}

impl SymfonyPipeline {
    pub fn new(
        request: CreateSymfonyProjectRequest,
        emitter: EventEmitter,
        service_ports: EnvServicePorts,
        step_offset: u32,
        app_url: String,
        native_database: Option<NativeDatabase>,
    ) -> Self {
        Self {
            request,
            emitter,
            service_ports,
            step_offset,
            app_url,
            native_database,
        }
    }

    /// Computes the pipeline step count without constructing a full pipeline.
    pub fn step_count(request: &CreateSymfonyProjectRequest) -> u32 {
        compute_symfony_active_steps(request).len() as u32
    }

    /// Runs all pipeline steps. On failure, cleans up the project directory.
    pub async fn run(&self, parent_dir: &Path) -> Result<PathBuf> {
        log::info!(
            "[Generation] Creating Symfony project '{}' (PHP {}, type={:?})",
            self.request.project_name,
            self.request.php_version,
            self.request.project_type,
        );
        let project_path = parent_dir.join(&self.request.project_name);

        match self.run_steps(parent_dir, &project_path).await {
            Ok(()) => Ok(project_path),
            Err(e) => {
                log::error!("[Generation] Pipeline failed: {e}");
                if project_path.exists() {
                    log::warn!(
                        "[Generation] Cleaning up failed project at {}",
                        project_path.display()
                    );
                    let _ = tokio::fs::remove_dir_all(&project_path).await;
                }
                Err(e)
            }
        }
    }

    async fn run_steps(&self, parent_dir: &Path, project_path: &Path) -> Result<()> {
        let active: Vec<SymfonyStep> = SYMFONY_STEP_ORDER
            .into_iter()
            .filter(|step| step.is_active(&self.request))
            .collect();
        let total = active.len() as u32;

        for (index, step) in active.iter().enumerate() {
            self.emit_progress(step.name(), index as u32, total);
            self.run_step(*step, parent_dir, project_path).await?;
        }

        self.emit_progress("complete", total, total);
        Ok(())
    }

    /// Executes a single step. This match is the only place the step→action
    /// mapping lives; order and activation come from [`SYMFONY_STEP_ORDER`] /
    /// [`SymfonyStep::is_active`].
    async fn run_step(
        &self,
        step: SymfonyStep,
        parent_dir: &Path,
        project_path: &Path,
    ) -> Result<()> {
        match step {
            SymfonyStep::CreatingProject => {
                scaffold::scaffold_symfony(&self.request, parent_dir, &self.emitter).await
            }
            SymfonyStep::ConfiguringEnvironment => {
                env_config::configure_symfony_env(
                    &self.request,
                    &self.service_ports,
                    project_path,
                    &self.app_url,
                )
                .await
            }
            SymfonyStep::CreatingDatabase => {
                if let Some(target) = &self.native_database {
                    // The name matches the DATABASE_URL's path by construction:
                    // both derive from the same app_url slug.
                    database::create_database(
                        target,
                        &env_config::database_name(&self.app_url),
                        &self.emitter,
                    )
                    .await
                } else {
                    // Container mode, or the native service was not observed
                    // running: no gesture on a state the pipeline has not
                    // observed — the pod (ADR 0016) or the user handles it.
                    log::info!(
                        "[Projects] Database creation skipped: no running native database service"
                    );
                    Ok(())
                }
            }
            SymfonyStep::ConfiguringProxies => {
                // Behind the Container reverse proxy the app receives plain
                // HTTP: without trusted proxies, HTTPS detection and URL
                // generation break — same reason as the Laravel step.
                proxies::configure_symfony_trusted_proxies(project_path).await
            }
            SymfonyStep::InitializingGit => git_init::git_init(project_path, &self.emitter).await,
        }
    }

    fn emit_progress(&self, step: &str, current: u32, total: u32) {
        emit_generation_progress(
            &self.emitter,
            step,
            self.step_offset + current + 1,
            self.step_offset + total,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::projects::generation::model::*;
    use crate::domain::services::datastore::model::{ServiceType, ServiceVersion};

    fn base_request() -> CreateLaravelProjectRequest {
        CreateLaravelProjectRequest {
            directory: "dir".into(),
            project_name: "test".into(),
            php_version: "8.4".into(),
            mode: crate::domain::projects::DevMode::Native,
            database: Database::Sqlite,
            starter_kit: StarterKit::None,
            custom_starter_kit_repo: String::new(),
            authentication: Authentication::Native,
            volt: false,
            testing_framework: TestingFramework::Pest,
            js_package_manager: JsPackageManager::Bun,
            queue_service: QueueService::None,
            queue_backend: QueueBackend::Redis,
            task_scheduler: false,
            reverb: false,
            octane: false,
            scout: false,
            s3_storage: false,
            outdated_datastore_choices: OutdatedDatastoreChoices::default(),
        }
    }

    #[test]
    fn test_dynamic_steps_default() {
        let req = base_request();
        let steps = compute_active_steps(&req);
        // Pest is selected → configuringTests included
        // No optional packages → installingPackages excluded
        // SQLite → creatingDatabase excluded (nothing to create on a service)
        assert!(steps.contains(&"creatingProject"));
        assert!(steps.contains(&"configuringTests"));
        assert!(!steps.contains(&"installingPackages"));
        assert!(!steps.contains(&"installingBun"));
        assert!(!steps.contains(&"creatingDatabase"));
        assert_eq!(steps.len(), 9);
    }

    #[test]
    fn test_dynamic_steps_service_database() {
        let mut req = base_request();
        req.database = Database::Mariadb;
        let steps = compute_active_steps(&req);
        assert!(steps.contains(&"creatingDatabase"));
        assert_eq!(steps.len(), 10);
        // The database must exist before `php artisan migrate` touches it,
        // and its name comes from the .env written just before.
        let env = steps
            .iter()
            .position(|s| *s == "configuringEnvironment")
            .unwrap();
        let create = steps.iter().position(|s| *s == "creatingDatabase").unwrap();
        let migrate = steps
            .iter()
            .position(|s| *s == "runningMigrations")
            .unwrap();
        assert!(env < create && create < migrate);
    }

    #[test]
    fn test_dynamic_steps_phpunit_no_packages() {
        let mut req = base_request();
        req.testing_framework = TestingFramework::Phpunit;
        let steps = compute_active_steps(&req);
        assert!(!steps.contains(&"configuringTests"));
        assert!(!steps.contains(&"installingPackages"));
        assert_eq!(steps.len(), 8);
    }

    #[test]
    fn test_dynamic_steps_with_packages() {
        let mut req = base_request();
        req.reverb = true;
        let steps = compute_active_steps(&req);
        assert!(steps.contains(&"installingPackages"));
        assert_eq!(steps.len(), 10);
    }

    #[test]
    fn test_dynamic_steps_all_features() {
        let mut req = base_request();
        req.reverb = true;
        req.octane = true;
        req.scout = true;
        req.s3_storage = true;
        let steps = compute_active_steps(&req);
        assert_eq!(steps.len(), 10);
    }

    fn base_symfony_request() -> CreateSymfonyProjectRequest {
        CreateSymfonyProjectRequest {
            directory: "dir".into(),
            project_name: "test".into(),
            php_version: "8.4".into(),
            mode: crate::domain::projects::DevMode::Native,
            database: Database::Sqlite,
            project_type: SymfonyProjectType::Webapp,
            outdated_datastore_choices: OutdatedDatastoreChoices::default(),
        }
    }

    #[test]
    fn test_symfony_steps_sqlite() {
        let req = base_symfony_request();
        let steps = compute_symfony_active_steps(&req);
        // SQLite → creatingDatabase excluded (nothing to create on a service)
        assert_eq!(
            steps,
            vec![
                "creatingProject",
                "configuringEnvironment",
                "configuringProxies",
                "initializingGit"
            ]
        );
        assert_eq!(SymfonyPipeline::step_count(&req), 4);
    }

    #[test]
    fn test_symfony_steps_service_database() {
        let mut req = base_symfony_request();
        req.database = Database::Postgresql;
        let steps = compute_symfony_active_steps(&req);
        // The database must exist before the developer's doctrine:migrations
        // touches it, and its name comes from the .env written just before.
        assert_eq!(
            steps,
            vec![
                "creatingProject",
                "configuringEnvironment",
                "creatingDatabase",
                "configuringProxies",
                "initializingGit"
            ]
        );
    }

    fn installed_service(id: &str, major: &str, minor: &str, port: u16) -> ServiceVersion {
        ServiceVersion {
            id: id.into(),
            service_type: ServiceType::MariaDB,
            major: major.into(),
            minor: minor.into(),
            archive_sha256: "test-archive".into(),
            port,
            auto_start: true,
            installed_at: String::new(),
        }
    }

    #[test]
    fn test_select_database_service_prefers_highest_major() {
        // Two installed majors: the plan starts the best installed, so the
        // resolution must follow it, not the first row returned.
        let services = vec![
            installed_service("mariadb-10", "10", "10.11.2", 3306),
            installed_service("mariadb-11", "11", "11.4.2", 3307),
        ];
        let selected = select_database_service(
            &services,
            ServiceType::MariaDB,
            &OutdatedDatastoreChoices::default(),
        )
        .unwrap();
        assert_eq!(selected.id, "mariadb-11");
    }

    #[test]
    fn test_select_database_service_honors_start_choice() {
        // The user chose to keep the older installed service: the .env must
        // point at it, not at the newer major.
        let services = vec![
            installed_service("mariadb-10", "10", "10.11.2", 3306),
            installed_service("mariadb-11", "11", "11.4.2", 3307),
        ];
        let choices = OutdatedDatastoreChoices {
            datastores: vec![DatastoreSetup {
                service_type: ServiceType::MariaDB,
                action: DatastoreAction::Start {
                    service_id: "mariadb-10".into(),
                },
            }],
        };
        let selected = select_database_service(&services, ServiceType::MariaDB, &choices).unwrap();
        assert_eq!(selected.id, "mariadb-10");
    }

    #[test]
    fn test_select_database_service_honors_install_choice() {
        let services = vec![
            installed_service("mariadb-10", "10", "10.11.2", 3306),
            installed_service("mariadb-11", "11", "11.4.2", 3307),
        ];
        let choices = OutdatedDatastoreChoices {
            datastores: vec![DatastoreSetup {
                service_type: ServiceType::MariaDB,
                action: DatastoreAction::Install { major: "11".into() },
            }],
        };
        let selected = select_database_service(&services, ServiceType::MariaDB, &choices).unwrap();
        assert_eq!(selected.id, "mariadb-11");
    }

    #[test]
    fn test_progress_calculation() {
        // After 3 of 10 steps: progress = 3/10 * 100 = 30%
        let progress = f64::from(3u32) / f64::from(10u32) * 100.0;
        assert!((progress - 30.0).abs() < f64::EPSILON);
    }
}
