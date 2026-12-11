//! The native Octane of a project under Windows, driven on the live
//! application state of a disposable hosted runner (issue #487).
//!
//! Every test here is ignored, and refuses to run anywhere but on a hosted
//! runner its workflow opted in: it installs the native PHP of the app and
//! its FrankenPHP, and starts servers. The runner,
//! `scripts/testing/windows-octane-bench/bench.ps1`, owns what the app does not
//! do itself: the Laravel tree, its edits, the requests and the reads of the
//! listeners and processes it compares.
//!
//! Each test is one gesture of the app and one process, sharing the app data
//! directory and its database with the next, as two launches of the app
//! would.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use crate::domain::projects::DevMode;
use crate::domain::projects::model::CreateProjectRequest;
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::infra::paths;
use crate::shared::event_emitter::EventEmitter;
use crate::state::AppState;

/// The opt-in every test of this bench requires.
const OPT_IN: &str = "FADOGEN_DISPOSABLE_WINDOWS_BENCH";
/// The app data directory the tests share, as launches of the app would.
const DATA_DIR: &str = "FADOGEN_WINDOWS_BENCH_DATA";
/// The Laravel tree the runner prepared, with Octane required.
const PROJECT_PATH: &str = "FADOGEN_WINDOWS_BENCH_PROJECT";
/// The name of the project, which gives its slug and its local domain.
const PROJECT_NAME: &str = "FADOGEN_WINDOWS_BENCH_NAME";
/// The file whose appearance releases the test that holds the server.
const RELEASE_FILE: &str = "FADOGEN_WINDOWS_BENCH_RELEASE";
/// The PHP line of the project.
const PHP_VERSION: &str = "8.4";
/// The PHP line a server runs on when the bench removes it.
const REMOVED_PHP_VERSION: &str = "8.5";

/// Prints what the app logs from a warning up, the only place a gesture says
/// why a step of it failed.
struct BenchLog;

impl log::Log for BenchLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            println!("[bench] log {} {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}

fn required(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} must be set by the runner"))
}

/// Refuses any host but a hosted runner its workflow opted in, then builds
/// the application state over the shared app data directory.
async fn bench_state() -> AppState {
    assert_eq!(std::env::var(OPT_IN).as_deref(), Ok("1"));
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted"),
        "this bench only runs on a disposable hosted runner"
    );
    if log::set_logger(&BenchLog).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
    let data = PathBuf::from(required(DATA_DIR));
    std::fs::create_dir_all(&data).expect("app data directory");
    paths::init_test_app_data_dir(data.clone());
    paths::ensure_dirs().expect("app directories");
    let url = format!("sqlite:{}?mode=rwc", data.join("bench.sqlite").display());
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(5)
        .connect(&url)
        .await
        .expect("bench database");
    sqlx::migrate!().run(&pool).await.expect("migrations");
    crate::domain::services::php::repository::set_default_php_version(&pool, PHP_VERSION)
        .await
        .expect("default PHP version");
    let emitter: EventEmitter = Arc::new(|event: &str, _: serde_json::Value| {
        println!("[bench] event {event}");
    });
    AppState::new(pool, emitter)
}

/// The project of the bench, created native with Octane on at its first
/// use, as a project detected in a watched directory whose developer turned
/// Octane on.
async fn bench_project(state: &AppState) -> crate::domain::projects::Project {
    let name = required(PROJECT_NAME);
    let repository = SqliteProjectRepository::new(state.db.clone());
    if let Some(project) = repository
        .get_by_path(&required(PROJECT_PATH))
        .await
        .expect("projects")
    {
        return project;
    }
    repository
        .create(
            CreateProjectRequest {
                name: name.clone(),
                path: required(PROJECT_PATH),
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane: true,
            },
            &format!("https://{name}.dev.localhost"),
            PHP_VERSION,
        )
        .await
        .expect("create the bench project")
}

#[tokio::test]
#[ignore = "requires the disposable Windows runner of the native Octane bench"]
async fn windows_octane_bench_installs_php_and_frankenphp() {
    // The native PHP of the project through the app, then the FrankenPHP of
    // its version, which a first native Octane start installs on demand.
    let state = bench_state().await;
    if !crate::domain::services::php::manager::is_version_installed(PHP_VERSION) {
        let started = Instant::now();
        state
            .php
            .service
            .download_version(&state.emitter, PHP_VERSION)
            .await
            .unwrap_or_else(|e| panic!("native PHP {PHP_VERSION}: {e}"));
        println!(
            "[bench] php {PHP_VERSION} installed in {:?}",
            started.elapsed()
        );
    }
    let started = Instant::now();
    let frankenphp = crate::domain::services::php::frankenphp::ensure(&state.emitter, PHP_VERSION)
        .await
        .unwrap_or_else(|e| panic!("FrankenPHP of PHP {PHP_VERSION}: {e}"));
    println!("[bench] frankenphp installed in {:?}", started.elapsed());
    println!("[bench] frankenphp {}", frankenphp.display());
    println!(
        "[bench] php binary {}",
        paths::php_binary_path(PHP_VERSION, "cli")
            .expect("php binary path")
            .display()
    );
    println!(
        "[bench] php config {}",
        paths::php_config_dir(PHP_VERSION)
            .expect("php config dir")
            .display()
    );
}

#[tokio::test]
#[ignore = "requires the disposable Windows runner of the native Octane bench"]
async fn windows_octane_bench_holds_native_octane() {
    // A launch of the app with the project in the Native mode, Octane on
    // (ADR 0028): its server starts on the FrankenPHP of its version, and
    // the watcher of ADR 0018 reloads it on saves. Both belong to this
    // process, as they belong to the running app, until the runner
    // releases them.
    let state = bench_state().await;
    let project = bench_project(&state).await;
    let started = Instant::now();
    super::start_all_native_octane(&state).await;
    let server = state.projects.native_octane.state(&project.id);
    println!(
        "[bench] native octane launch in {:?}: {server:?}",
        started.elapsed()
    );
    let error = state
        .project_reconciliation_errors
        .read()
        .await
        .get(&project.id)
        .cloned();
    assert!(error.is_none(), "the launch recorded {error:?}");
    let watched = state
        .projects
        .octane_watchers
        .read()
        .await
        .get(&project.id)
        .map(|handle| handle.server());
    println!("[bench] watcher {watched:?}");
    assert_eq!(
        watched,
        Some(crate::domain::services::mode::octane::OctaneServer::Native)
    );
    let project = bench_project(&state).await;
    let (Some(port), Some(admin)) = (project.octane_port, project.octane_admin_port) else {
        panic!("the server runs without its ports: {project:?}");
    };
    assert_eq!(
        server,
        crate::domain::services::php::native_octane::NativeOctaneState::Running { port }
    );
    println!("[bench] native octane held on {port} admin {admin}");
    println!("[bench] pid {}", std::process::id());
    let release = PathBuf::from(required(RELEASE_FILE));
    while !release.exists() {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    state.projects.octane_watchers.write().await.clear();
    let stopping = Instant::now();
    state.projects.native_octane.stop_all().await;
    println!("[bench] native octane stopped in {:?}", stopping.elapsed());
}

#[tokio::test]
#[ignore = "requires the disposable Windows runner of the native Octane bench"]
async fn windows_octane_bench_removes_the_php_of_a_running_server() {
    // The removal of the PHP version a server runs on: Windows refuses to
    // delete the `frankenphp.exe` and the DLLs a running server holds, so
    // the app stops the server first, then starts it again on the version
    // its project moves to, the default (ADR 0028). The server then belongs
    // to this process, as it belongs to the running app, until the runner
    // releases it.
    let state = bench_state().await;
    let project = bench_project(&state).await;
    if !crate::domain::services::php::manager::is_version_installed(REMOVED_PHP_VERSION) {
        state
            .php
            .service
            .download_version(&state.emitter, REMOVED_PHP_VERSION)
            .await
            .unwrap_or_else(|e| panic!("native PHP {REMOVED_PHP_VERSION}: {e}"));
    }
    crate::domain::services::php::frankenphp::ensure(&state.emitter, REMOVED_PHP_VERSION)
        .await
        .unwrap_or_else(|e| panic!("FrankenPHP of PHP {REMOVED_PHP_VERSION}: {e}"));
    SqliteProjectRepository::new(state.db.clone())
        .update_php_version(&project.id, REMOVED_PHP_VERSION)
        .await
        .expect("pin the project to the version the bench removes");
    super::start_all_native_octane(&state).await;
    let project = bench_project(&state).await;
    let Some(port) = project.octane_port else {
        panic!("the server runs without its port: {project:?}");
    };
    assert_eq!(
        state.projects.native_octane.state(&project.id),
        crate::domain::services::php::native_octane::NativeOctaneState::Running { port }
    );
    println!("[bench] server on PHP {REMOVED_PHP_VERSION}, port {port}");

    let started = Instant::now();
    let removal = crate::commands::services::php::remove_php_version_on(
        &state,
        REMOVED_PHP_VERSION.to_string(),
    )
    .await;
    println!(
        "[bench] removal of PHP {REMOVED_PHP_VERSION} in {:?}: {removal:?}",
        started.elapsed()
    );
    removal.expect("the removal of the version a server runs on");
    assert!(!crate::domain::services::php::manager::is_version_installed(REMOVED_PHP_VERSION));
    let project = bench_project(&state).await;
    println!("[bench] project on PHP {}", project.php_version);
    let error = state
        .project_reconciliation_errors
        .read()
        .await
        .get(&project.id)
        .cloned();
    assert!(error.is_none(), "the restart recorded {error:?}");
    let (Some(port), Some(admin)) = (project.octane_port, project.octane_admin_port) else {
        panic!("the server runs without its ports: {project:?}");
    };
    assert_eq!(
        state.projects.native_octane.state(&project.id),
        crate::domain::services::php::native_octane::NativeOctaneState::Running { port }
    );
    println!("[bench] native octane held on {port} admin {admin}");
    let release = PathBuf::from(required(RELEASE_FILE));
    while !release.exists() {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    state.projects.octane_watchers.write().await.clear();
    state.projects.native_octane.stop_all().await;
    println!("[bench] native octane stopped");
}
