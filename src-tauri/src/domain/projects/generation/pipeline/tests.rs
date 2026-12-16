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
        runner: runner.with_scaffold(seed_scaffolded_tree),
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

fn symfony_pipeline(runner: ScriptedCommands) -> SymfonyPipeline<ScriptedCommands> {
    fn seed_symfony(project: &Path) {
        std::fs::create_dir_all(project.join("config").join("packages")).unwrap();
        std::fs::write(project.join(".env"), "APP_ENV=dev\n").unwrap();
    }
    SymfonyPipeline {
        runner: runner.with_scaffold(seed_symfony),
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
    }
}
mod failures;
mod laravel_run;
mod packages;
mod planning;
mod symfony_run;
