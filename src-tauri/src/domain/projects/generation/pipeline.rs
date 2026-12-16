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

/// A single pipeline step. The ordered list [`STEP_ORDER`] together with
/// [`Step::is_active`] is the one source of truth for which steps run, in what
/// order, and how many, both the progress count and the executor derive from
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

pub struct LaravelPipeline<R: CommandRunner = SpawningCommands> {
    /// The process seam every step runs its commands through.
    pub runner: R,
    /// The resolved tooling the steps build their commands from.
    pub tooling: GenerationTooling,
    pub request: CreateLaravelProjectRequest,
    pub emitter: EventEmitter,
    pub service_ports: EnvServicePorts,
    /// Offset for step numbering to account for pre-pipeline steps (bun, service installs, starts).
    pub step_offset: u32,
    /// The project's resolved `local_url`, used as the authoritative `APP_URL`.
    pub app_url: String,
    /// Container mode with a service-backed database: the pod member that
    /// will serve it is not running during generation, and the native
    /// datastores must stay stopped, `php artisan migrate` would fail and
    /// roll the whole creation back. SQLite migrates without any service
    /// and is never skipped (review of PR #63).
    pub skip_service_migrations: bool,
    /// The native database service observed running at the port the `.env`
    /// points at, when the project's database is service-backed and the app
    /// runs in Native mode. `None` keeps the creation step inert: in
    /// Container mode the pod bootstraps the database from the `.env`
    /// (ADR 0016), and an unobserved service must never be acted on.
    pub native_database: Option<NativeDatabase>,
    /// The Bun version `packageManager` is pinned to, resolved by the caller
    /// when the request selects Bun: the pipeline never reaches the network.
    pub bun_version: Option<String>,
}

impl LaravelPipeline {
    /// Computes the pipeline step count without constructing a full pipeline.
    pub fn step_count(request: &CreateLaravelProjectRequest) -> u32 {
        compute_active_steps(request).len() as u32
    }
}

impl<R: CommandRunner> LaravelPipeline<R> {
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
                scaffold::scaffold(
                    &self.runner,
                    &self.tooling,
                    &self.request,
                    parent_dir,
                    &self.emitter,
                )
                .await
            }
            Step::PostInstall => {
                post_install::post_install(
                    &self.runner,
                    &self.tooling,
                    &self.request,
                    project_path,
                    self.bun_version.as_deref(),
                    &self.emitter,
                )
                .await
            }
            Step::InstallingJsDeps => {
                js_deps::install_js_deps(
                    &self.runner,
                    &self.tooling,
                    &self.request,
                    project_path,
                    &self.emitter,
                )
                .await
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
                    &self.tooling.server_cert,
                    &self.tooling.server_key,
                )
                .await
            }
            Step::CreatingDatabase => {
                if let Some(target) = &self.native_database {
                    // The name matches the .env's DB_DATABASE by construction:
                    // both derive from the same app_url slug.
                    database::create_database(
                        &self.runner,
                        target,
                        &env_config::database_name(&self.app_url),
                        &self.emitter,
                    )
                    .await
                } else {
                    // Container mode, or the native service was not observed
                    // running: no gesture on a state the pipeline has not
                    // observed, the pod (ADR 0016) or the user handles it.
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
                        &self.runner,
                        &self.tooling,
                        project_path,
                        &self.emitter,
                    )
                    .await
                }
            }
            Step::ConfiguringTests => {
                testing::configure_testing(
                    &self.runner,
                    &self.tooling,
                    &self.request,
                    project_path,
                    &self.emitter,
                )
                .await
            }
            Step::InstallingPackages => {
                packages::install_packages(
                    &self.runner,
                    &self.tooling,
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
            Step::InitializingGit => git_init::git_init(project_path).await,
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

pub struct SymfonyPipeline<R: CommandRunner = SpawningCommands> {
    /// The process seam every step runs its commands through.
    pub runner: R,
    /// The resolved tooling the steps build their commands from.
    pub tooling: GenerationTooling,
    pub request: CreateSymfonyProjectRequest,
    pub emitter: EventEmitter,
    pub service_ports: EnvServicePorts,
    /// Offset for step numbering to account for pre-pipeline steps (service installs, starts).
    pub step_offset: u32,
    /// The project's resolved `local_url`; its hostname slug names the database.
    pub app_url: String,
    /// Same fail-closed contract as [`LaravelPipeline::native_database`]:
    /// `None` keeps the creation step inert, in Container mode the pod
    /// bootstraps the database from the `.env` (ADR 0016).
    pub native_database: Option<NativeDatabase>,
}

impl SymfonyPipeline {
    /// Computes the pipeline step count without constructing a full pipeline.
    pub fn step_count(request: &CreateSymfonyProjectRequest) -> u32 {
        compute_symfony_active_steps(request).len() as u32
    }
}

impl<R: CommandRunner> SymfonyPipeline<R> {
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
                scaffold::scaffold_symfony(
                    &self.runner,
                    &self.tooling,
                    &self.request,
                    parent_dir,
                    &self.emitter,
                )
                .await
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
                        &self.runner,
                        target,
                        &env_config::database_name(&self.app_url),
                        &self.emitter,
                    )
                    .await
                } else {
                    // Container mode, or the native service was not observed
                    // running: no gesture on a state the pipeline has not
                    // observed, the pod (ADR 0016) or the user handles it.
                    log::info!(
                        "[Projects] Database creation skipped: no running native database service"
                    );
                    Ok(())
                }
            }
            SymfonyStep::ConfiguringProxies => {
                // Behind the Container reverse proxy the app receives plain
                // HTTP: without trusted proxies, HTTPS detection and URL
                // generation break, same reason as the Laravel step.
                proxies::configure_symfony_trusted_proxies(project_path).await
            }
            SymfonyStep::InitializingGit => git_init::git_init(project_path).await,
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
    use crate::domain::projects::generation::process::GenerationTooling;
    use crate::domain::projects::generation::scripted_commands::{
        ScriptedCommands, command_failed, silent_emitter,
    };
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

    fn test_tooling() -> GenerationTooling {
        GenerationTooling {
            php_cli: "/tools/php84/php-cli".into(),
            php_config_dir: "/conf/php/8.4".into(),
            composer_phar: "/tools/composer.phar".into(),
            vp: Some("/tools/vp/bin/vp".into()),
            server_cert: "/pki/server.crt".into(),
            server_key: "/pki/server.key".into(),
        }
    }

    fn native_pipeline(runner: ScriptedCommands) -> LaravelPipeline<ScriptedCommands> {
        LaravelPipeline {
            runner,
            tooling: test_tooling(),
            request: base_request(),
            emitter: silent_emitter(),
            service_ports: EnvServicePorts {
                db_port: None,
                db_server_version: None,
                redis_port: None,
                typesense_port: None,
                garage_s3_port: None,
                garage_in_pod: false,
            },
            step_offset: 0,
            app_url: "https://test.dev.localhost".into(),
            skip_service_migrations: false,
            native_database: None,
            bun_version: Some("1.2.3".into()),
        }
    }

    /// Lays down the files `composer create-project` leaves behind, the ones
    /// the steps without a process read and edit.
    fn seed_scaffolded_tree(project: &Path) {
        std::fs::create_dir_all(project.join("bootstrap")).unwrap();
        std::fs::create_dir_all(project.join("database")).unwrap();
        std::fs::write(
            project.join(".env"),
            "APP_NAME=Laravel\nAPP_URL=http://localhost\n",
        )
        .unwrap();
        std::fs::write(
            project.join("bootstrap").join("app.php"),
            "<?php\nreturn Application::configure(basePath: dirname(__DIR__))\n    ->withMiddleware(function (Middleware $middleware): void {\n        //\n    })->create();\n",
        )
        .unwrap();
        std::fs::write(
            project.join("package.json"),
            "{\"devDependencies\": {\"laravel-vite-plugin\": \"^2.0\"}}\n",
        )
        .unwrap();
    }

    /// The paths the commit at HEAD records.
    fn committed_tree(project: &Path) -> Vec<String> {
        let repo = gix::open(project).unwrap();
        let tree = repo.head_tree_id().unwrap();
        let index = repo.index_from_tree(&tree).unwrap();
        let mut paths: Vec<String> = index
            .entries()
            .iter()
            .map(|entry| entry.path(&index).to_string())
            .collect();
        paths.sort();
        paths
    }

    /// Every file of the tree but the repository itself.
    fn worktree_files(project: &Path) -> Vec<String> {
        fn walk(dir: &Path, prefix: &str, paths: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                let path = format!("{prefix}{name}");
                if entry.file_type().unwrap().is_dir() {
                    if path != ".git" {
                        walk(&entry.path(), &format!("{path}/"), paths);
                    }
                } else {
                    paths.push(path);
                }
            }
        }
        let mut paths = Vec::new();
        walk(project, "", &mut paths);
        paths.sort();
        assert!(!paths.is_empty());
        paths
    }

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(ToString::to_string).collect()
    }

    #[tokio::test]
    async fn a_laravel_generation_runs_every_command_in_order_without_a_process() {
        let parent = tempfile::tempdir().unwrap();
        let project = parent.path().join("test");
        seed_scaffolded_tree(&project);
        let pipeline = native_pipeline(ScriptedCommands::new().oks(8));

        let generated = pipeline.run(parent.path()).await.unwrap();

        assert_eq!(generated, project);
        let php = "/tools/php84/php-cli";
        let composer = "/tools/composer.phar";
        let pest = project.join("vendor").join("bin").join("pest");
        let pest = pest.to_str().unwrap();
        let expected: Vec<(&str, &str, Vec<String>, &Path)> = vec![
            (
                "scaffold",
                php,
                strings(&[
                    composer,
                    "create-project",
                    "laravel/laravel:^12",
                    "test",
                    "--no-interaction",
                    "--remove-vcs",
                    "--prefer-dist",
                    "--no-scripts",
                ]),
                parent.path(),
            ),
            (
                "post-root-package-install",
                php,
                strings(&[composer, "run", "post-root-package-install"]),
                &project,
            ),
            (
                "key:generate",
                php,
                strings(&["artisan", "key:generate", "--ansi"]),
                &project,
            ),
            (
                "js-deps",
                "/tools/vp/bin/vp",
                strings(&["install"]),
                &project,
            ),
            (
                "migrations",
                php,
                strings(&["artisan", "migrate", "--force", "--no-interaction"]),
                &project,
            ),
            (
                "testing:remove-phpunit",
                php,
                strings(&[
                    composer,
                    "remove",
                    "phpunit/phpunit",
                    "--dev",
                    "--no-interaction",
                ]),
                &project,
            ),
            (
                "testing:install-pest",
                php,
                strings(&[
                    composer,
                    "require",
                    "pestphp/pest",
                    "pestphp/pest-plugin-laravel",
                    "--dev",
                    "--no-interaction",
                ]),
                &project,
            ),
            (
                "testing:pest-init",
                php,
                strings(&[pest, "--init"]),
                &project,
            ),
        ];
        let calls = pipeline.runner.calls();
        let recorded: Vec<(&str, &str, Vec<String>, &Path)> = calls
            .iter()
            .map(|call| {
                (
                    call.step.as_str(),
                    call.program.as_str(),
                    call.args.clone(),
                    call.current_dir
                        .as_deref()
                        .expect("every command sets its directory"),
                )
            })
            .collect();
        assert_eq!(recorded, expected);
        // The last step commits the tree in process, without a command.
        assert_eq!(worktree_files(&project), committed_tree(&project));

        // Every PHP command loads the php.ini of the project's version.
        let ini_env = crate::infra::paths::php_ini_env(Path::new("/conf/php/8.4"));
        for call in calls.iter().filter(|call| call.program == php) {
            for (key, value) in &ini_env {
                assert_eq!(call.env(key), value.to_str(), "{} {key}", call.step);
            }
        }

        // The Bun version resolved ahead of the pipeline pins the manager,
        // and the Vite server gets the certificate the tooling names.
        let package = std::fs::read_to_string(project.join("package.json")).unwrap();
        assert!(
            package.contains("\"packageManager\": \"bun@1.2.3\""),
            "{package}"
        );
        let env = std::fs::read_to_string(project.join(".env")).unwrap();
        assert!(
            env.contains("VITE_DEV_SERVER_CERT='/pki/server.crt'"),
            "{env}"
        );
        assert!(
            env.contains("VITE_DEV_SERVER_KEY='/pki/server.key'"),
            "{env}"
        );
    }

    #[tokio::test]
    async fn a_generated_redis_horizon_scout_env_carries_the_slug_prefixes_the_switch_reads() {
        use crate::domain::services::mode::cache_prefixes;
        use crate::domain::services::mode::env_services::{Dialect, lookup};
        use crate::domain::units::catalog::CachePrefixes;

        // The whole chain on the scaffold `composer create-project` leaves,
        // then the `.env` read back the way the switch reads it to copy the
        // project's keys: the prefixes it finds are the ones written.
        let parent = tempfile::tempdir().unwrap();
        let project = parent.path().join("test");
        seed_scaffolded_tree(&project);
        let mut pipeline = native_pipeline(ScriptedCommands::new().oks(15));
        pipeline.request.queue_service = QueueService::Horizon;
        pipeline.request.queue_backend = QueueBackend::Valkey;
        pipeline.request.scout = true;
        pipeline.app_url = "https://my-app-2.dev.localhost".into();

        pipeline.run(parent.path()).await.unwrap();

        let env = std::fs::read_to_string(project.join(".env")).unwrap();
        let named = |key: &str| lookup(&env, key, Dialect::Laravel);
        assert_eq!(named("REDIS_PREFIX").as_deref(), Some("my-app-2-database-"));
        assert_eq!(
            named("HORIZON_PREFIX").as_deref(),
            Some("my-app-2-horizon:")
        );
        assert_eq!(named("SCOUT_PREFIX").as_deref(), Some("my-app-2_"));
        assert_eq!(named("APP_NAME").as_deref(), Some("Laravel"));
        assert_eq!(named("CACHE_PREFIX"), None);
        assert_eq!(
            cache_prefixes::laravel(&named),
            CachePrefixes::Known(vec![
                "my-app-2-database-".into(),
                "my-app-2-horizon:".into(),
            ])
        );
    }

    #[tokio::test]
    async fn a_garage_the_pod_will_carry_asks_nothing_of_a_native_garage() {
        // On a platform with no native Garage the bucket cannot be created
        // at generation time: no native binary exists to create it, and the
        // member's own initialization creates the one this `.env` names
        // (ADR 0025). The step requires the package, writes the `.env`, and
        // runs no native `garage` at all, which no test host has installed.
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join(".env"), "APP_NAME=test\n").unwrap();
        let mut request = base_request();
        request.s3_storage = true;
        let runner = ScriptedCommands::new().oks(1);
        let ports = EnvServicePorts {
            db_port: None,
            db_server_version: None,
            redis_port: None,
            typesense_port: None,
            garage_s3_port: None,
            garage_in_pod: true,
        };

        crate::domain::projects::generation::steps::packages::install_packages(
            &runner,
            &test_tooling(),
            &request,
            &ports,
            project.path(),
            "https://test.dev.localhost",
            &silent_emitter(),
        )
        .await
        .expect("no native Garage is needed");

        assert_eq!(runner.steps(), ["packages:s3"]);
        let env = std::fs::read_to_string(project.path().join(".env")).unwrap();
        assert!(env.contains("AWS_ENDPOINT=http://127.0.0.1:3900"), "{env}");
        assert!(env.contains("AWS_BUCKET="), "{env}");
    }

    /// Runs the package step alone on an empty `.env` and returns what it
    /// wrote there.
    async fn packages_env(
        runner: &ScriptedCommands,
        request: &CreateLaravelProjectRequest,
        ports: &EnvServicePorts,
    ) -> String {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join(".env"), "").unwrap();
        crate::domain::projects::generation::steps::packages::install_packages(
            runner,
            &test_tooling(),
            request,
            ports,
            project.path(),
            "https://myapp.dev.localhost",
            &silent_emitter(),
        )
        .await
        .expect("the package step runs on scripted commands");
        std::fs::read_to_string(project.path().join(".env")).unwrap()
    }

    /// The `KEY=value` lines of a block, the page's or the one the
    /// generation's writer appends: one line per key, never quoted.
    fn env_pairs(text: &str) -> std::collections::BTreeMap<String, String> {
        text.lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    }

    #[tokio::test]
    async fn the_garage_page_offers_the_generated_s3_block_but_its_project_choices() {
        let mut request = base_request();
        request.s3_storage = true;
        let ports = EnvServicePorts {
            db_port: None,
            db_server_version: None,
            redis_port: None,
            typesense_port: None,
            garage_s3_port: Some(3910),
            // Spares the test a native Garage to create the bucket in: the
            // `.env` the step writes is the same either way.
            garage_in_pod: true,
        };
        let written =
            env_pairs(&packages_env(&ScriptedCommands::new().oks(1), &request, &ports).await);

        // The page knows no project: which disk is the default is the
        // project's choice, and the bucket is its own to name.
        let mut expected = written;
        expected.remove("FILESYSTEM_DISK");
        expected.insert("AWS_BUCKET".into(), "your-bucket-name".into());
        let block = crate::domain::services::garage::credentials::for_port(3910);
        assert_eq!(env_pairs(&block.env_string), expected);
    }

    #[tokio::test]
    async fn the_typesense_page_offers_the_generated_scout_block_but_its_project_choices() {
        let mut request = base_request();
        request.scout = true;
        let ports = EnvServicePorts {
            db_port: None,
            db_server_version: None,
            redis_port: None,
            typesense_port: Some(8109),
            garage_s3_port: None,
            garage_in_pod: false,
        };
        let written =
            env_pairs(&packages_env(&ScriptedCommands::new().oks(2), &request, &ports).await);

        // The page knows no project: whether Scout indexes through a queue
        // is the project's choice, true only where a worker runs, and the
        // prefix of its collections is its own.
        let mut expected = written;
        expected.remove("SCOUT_QUEUE");
        expected.remove("SCOUT_PREFIX");
        let block = crate::domain::services::typesense::credentials::for_port(8109);
        assert_eq!(env_pairs(&block.env_string), expected);
    }

    #[tokio::test]
    async fn a_refused_command_abandons_the_next_steps_and_removes_the_project() {
        let parent = tempfile::tempdir().unwrap();
        let project = parent.path().join("test");
        seed_scaffolded_tree(&project);
        let runner = ScriptedCommands::new()
            .oks(3)
            .result(Err(command_failed("js-deps", "vp: install failed")));
        let pipeline = native_pipeline(runner);

        let error = pipeline.run(parent.path()).await.unwrap_err();

        assert!(matches!(
            error,
            crate::domain::projects::error::ProjectError::CommandFailed { ref command, .. }
                if command == "js-deps"
        ));
        assert_eq!(
            pipeline.runner.steps(),
            [
                "scaffold",
                "post-root-package-install",
                "key:generate",
                "js-deps"
            ]
        );
        assert!(
            !project.exists(),
            "the failed project's directory is removed"
        );
        assert!(
            parent.path().exists(),
            "the watched directory itself is kept"
        );
    }

    #[tokio::test]
    async fn a_symfony_webapp_generation_requires_its_pack_inside_the_project() {
        let parent = tempfile::tempdir().unwrap();
        let project = parent.path().join("test");
        std::fs::create_dir_all(project.join("config").join("packages")).unwrap();
        std::fs::write(project.join(".env"), "APP_ENV=dev\n").unwrap();
        let pipeline = SymfonyPipeline {
            runner: ScriptedCommands::new().oks(2),
            tooling: test_tooling(),
            request: base_symfony_request(),
            emitter: silent_emitter(),
            service_ports: EnvServicePorts {
                db_port: None,
                db_server_version: None,
                redis_port: None,
                typesense_port: None,
                garage_s3_port: None,
                garage_in_pod: false,
            },
            step_offset: 0,
            app_url: "https://test.dev.localhost".into(),
            native_database: None,
        };

        pipeline.run(parent.path()).await.unwrap();

        let calls = pipeline.runner.calls();
        assert_eq!(pipeline.runner.steps(), ["scaffold", "scaffold:webapp"]);
        assert_eq!(worktree_files(&project), committed_tree(&project));
        assert_eq!(
            calls[0].args,
            strings(&[
                "/tools/composer.phar",
                "create-project",
                "symfony/skeleton",
                "test",
                "--no-interaction",
                "--remove-vcs",
                "--prefer-dist",
            ])
        );
        assert_eq!(calls[0].current_dir.as_deref(), Some(parent.path()));
        assert_eq!(
            calls[1].args,
            strings(&[
                "/tools/composer.phar",
                "require",
                "webapp",
                "--no-interaction"
            ])
        );
        assert_eq!(calls[1].current_dir.as_deref(), Some(project.as_path()));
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

    #[tokio::test]
    async fn a_directory_created_after_the_name_check_is_left_intact() {
        let parent = tempfile::tempdir().unwrap();
        let existing = parent.path().join("test");
        std::fs::create_dir(&existing).unwrap();
        let file = existing.join("user.txt");
        std::fs::write(&file, "keep").unwrap();
        let pipeline = native_pipeline(ScriptedCommands::new().result(Err(command_failed("scaffold", "not empty"))));
        let result = pipeline.run(parent.path()).await;
        assert_eq!(std::fs::read_to_string(file).unwrap(), "keep");
        assert!(matches!(result, Err(crate::domain::projects::error::ProjectError::AlreadyExists(_))));
        assert!(pipeline.runner.steps().is_empty());
    }

    #[test]
    fn progress_reports_completed_steps_through_the_event_boundary() {
        let messages=std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let received=messages.clone();
        let emitter:EventEmitter=std::sync::Arc::new(move |name:&str,value:serde_json::Value| {
            assert_eq!(name, events::PROJECT_GENERATION_PROGRESS);
            received.lock().unwrap().push(value);
        });
        emit_generation_progress(&emitter,"creatingDatabase",4,10);
        let events=messages.lock().unwrap();
        assert_eq!(events.as_slice(),[serde_json::json!({
            "step":"creatingDatabase","progress":30.0,"currentStep":4,"totalSteps":10
        })]);
    }
}
