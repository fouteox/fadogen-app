//! The gestures of the Container mode, driven on the live application state
//! against a disposable Podman Machine of macOS (issues #235 and #236).
//!
//! Every test here is ignored, and refuses to run unless its runner isolated
//! Podman first: the Machine it drives lives under an `XDG_DATA_HOME` and an
//! `XDG_CONFIG_HOME` of the runner's own, marked by a file only the runner
//! writes, so no Machine of the user is ever listed, started or written to.
//! The runner, `scripts/testing/bench-machine.sh`, owns everything the app
//! does not do itself: the Laravel tree, the data on either side, the
//! Podman client on the PATH, the killed VM and the reads the note quotes.
//!
//! Each test is one gesture of the app and one process, sharing the app data
//! directory and its database with the next, as two launches of the app
//! would. A gesture is printed whatever it returns, so a gesture played
//! against a dead Machine reads as what the app would show; only the runner
//! decides, through `FADOGEN_MACHINE_BENCH_EXPECT`, that it must succeed.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use super::*;
use crate::commands::lifecycle::{ReconcileDriver, reconcile_container_workloads};
use crate::domain::projects::model::CreateProjectRequest;
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::services::datastore::model::ServiceType;
use crate::domain::services::datastore::repository as datastore_repository;
use crate::domain::services::mode::engine;
use crate::infra::podman::Channel;
use crate::shared::event_emitter::EventEmitter;

/// The opt-in every test of this bench requires.
const OPT_IN: &str = "FADOGEN_DISPOSABLE_MACHINE_BENCH";
/// The file the runner writes into the Podman data home it isolated.
const ISOLATION_MARKER: &str = "fadogen-machine-bench";
/// The app data directory the tests share, as launches of the app would.
const DATA_DIR: &str = "FADOGEN_MACHINE_BENCH_DATA";
/// The Laravel tree the runner prepared.
const PROJECT_PATH: &str = "FADOGEN_MACHINE_BENCH_PROJECT";
/// The name of the project, which gives its slug and its local domain.
const PROJECT_NAME: &str = "FADOGEN_MACHINE_BENCH_NAME";
/// The native services to hold, `type:major:port` separated by commas.
const NATIVES: &str = "FADOGEN_MACHINE_BENCH_NATIVES";
/// The file whose appearance releases the test that holds the natives.
const RELEASE_FILE: &str = "FADOGEN_MACHINE_BENCH_RELEASE";
/// `ok` when the runner needs the gesture to succeed.
const EXPECT: &str = "FADOGEN_MACHINE_BENCH_EXPECT";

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

fn expects_success() -> bool {
    std::env::var(EXPECT).as_deref() == Ok("ok")
}

/// Refuses any Podman the runner did not isolate, then builds the
/// application state over the shared app data directory.
async fn bench_state() -> AppState {
    assert_eq!(std::env::var(OPT_IN).as_deref(), Ok("1"));
    let data_home = PathBuf::from(required("XDG_DATA_HOME"));
    let config_home = PathBuf::from(required("XDG_CONFIG_HOME"));
    let home = PathBuf::from(required("HOME"));
    assert!(
        data_home.join(ISOLATION_MARKER).exists(),
        "this bench only drives a Machine its runner isolated under XDG_DATA_HOME"
    );
    assert_ne!(data_home, home.join(".local/share"));
    assert_ne!(config_home, home.join(".config"));
    assert_eq!(Platform::current().podman_channel(), Channel::Machine);
    if log::set_logger(&BenchLog).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
    let data = PathBuf::from(required(DATA_DIR));
    std::fs::create_dir_all(&data).expect("app data directory");
    paths::init_test_app_data_dir(data.clone());
    paths::ensure_dirs().expect("app directories");
    // Every launch of the app generates the local CA the main Caddyfile
    // loads, and Caddy panics on a missing root.
    crate::domain::services::caddy::pki::ensure_certs_generated().expect("local CA");
    let url = format!("sqlite:{}?mode=rwc", data.join("bench.sqlite").display());
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(5)
        .connect(&url)
        .await
        .expect("bench database");
    sqlx::migrate!().run(&pool).await.expect("migrations");
    // The default PHP the onboarding of the app records: the main Caddyfile
    // of the Proxy local is rendered from it.
    crate::domain::services::php::repository::set_default_php_version(&pool, "8.4")
        .await
        .expect("default PHP version");
    let emitter: EventEmitter = Arc::new(|event: &str, payload: serde_json::Value| {
        println!("[bench] event {event} {payload}");
    });
    AppState::new(pool, emitter)
}

/// The project of the bench, created native on its first use, as a project
/// detected in a watched directory is.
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
                octane: false,
            },
            &format!("https://{name}.dev.localhost"),
            "8.4",
        )
        .await
        .expect("create the bench project")
}

fn service_type(name: &str) -> ServiceType {
    match name {
        "mariadb" => ServiceType::MariaDB,
        "mysql" => ServiceType::MySQL,
        "postgresql" => ServiceType::PostgreSQL,
        "redis" => ServiceType::Redis,
        "valkey" => ServiceType::Valkey,
        other => panic!("unknown native service {other}"),
    }
}

/// What the polled status of the mode and the page of the project would
/// carry, read where the commands read them.
async fn print_mode_status(state: &AppState) {
    match get_status(
        &state.podman,
        Platform::current(),
        app_unit_paths().ok().as_ref(),
        &state.caddy.running,
        &state.db,
    )
    .await
    {
        Ok(status) => {
            println!(
                "[bench] status has_container_projects={} has_machine={} machine={:?} podman={:?}",
                status.has_container_projects, status.has_machine, status.machine, status.podman
            );
            for unit in status.units.unwrap_or_default() {
                println!("[bench] unit {unit:?}");
            }
        }
        Err(e) => println!("[bench] status error {e}: {e:?}"),
    }
    if let Ok(project) = SqliteProjectRepository::new(state.db.clone())
        .get_by_path(&required(PROJECT_PATH))
        .await
        && let Some(project) = project
    {
        let reference = paths::units_reference_dir().expect("reference directory");
        let pod = projects::recorded_pod_state(&state.db, &project.id, &reference).await;
        println!("[bench] project mode={:?} pod={pod:?}", project.mode);
    }
}

/// Prints a gesture the way the app would carry it to the UI, then fails
/// the test only where the runner needs it to succeed.
fn report(gesture: &str, started: Instant, outcome: Result<()>) {
    match &outcome {
        Ok(()) => println!("[bench] {gesture} in {:?}: Ok", started.elapsed()),
        Err(e) => println!(
            "[bench] {gesture} in {:?}: Err {e} | {e:?} | {}",
            started.elapsed(),
            serde_json::to_string(e).unwrap_or_default()
        ),
    }
    if expects_success() {
        outcome.unwrap_or_else(|e| panic!("{gesture} must succeed: {e:?}"));
    }
}

#[tokio::test]
#[ignore = "requires the isolated Podman Machine of the Machine bench"]
async fn machine_bench_detects_the_engine() {
    let state = bench_state().await;
    let status = engine::detect(&state.podman, Platform::current()).await;
    println!("[bench] detect {status:?}");
    if expects_success() {
        assert!(status.require_available().is_ok());
    }
}

#[tokio::test]
#[ignore = "requires the isolated Podman Machine of the Machine bench"]
async fn machine_bench_reads_the_status() {
    let state = bench_state().await;
    print_mode_status(&state).await;
}

#[tokio::test]
#[ignore = "requires the isolated Podman Machine of the Machine bench"]
async fn machine_bench_holds_the_native_services() {
    // The native side of the bench, installed and started by the app's own
    // services, then held until the runner releases it: the instances belong
    // to this process, as they belong to the running app.
    let state = bench_state().await;
    if !crate::domain::services::php::manager::is_version_installed("8.4") {
        let started = Instant::now();
        state
            .php
            .service
            .download_version(&state.emitter, "8.4")
            .await
            .expect("native PHP 8.4");
        println!("[bench] php 8.4 installed in {:?}", started.elapsed());
    }
    for native in required(NATIVES).split(',') {
        let parts: Vec<&str> = native.split(':').collect();
        let (kind, major, port) = (service_type(parts[0]), parts[1], parts[2].parse().unwrap());
        let started = Instant::now();
        if datastore_repository::is_service_installed(&state.db, kind, major)
            .await
            .expect("installed services")
        {
            let id =
                crate::domain::services::datastore::model::ServiceVersion::make_id(kind, major);
            state
                .datastore
                .service
                .start_service(&state.emitter, &id)
                .await
                .expect("start the native service");
        } else {
            state
                .datastore
                .service
                .install_service(&state.emitter, kind, major, port, true)
                .await
                .expect("install the native service");
        }
        println!("[bench] native {native} up in {:?}", started.elapsed());
    }
    println!("[bench] natives held");
    let release = PathBuf::from(required(RELEASE_FILE));
    while !release.exists() {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    crate::domain::services::datastore::manager::stop_all_services(
        state.datastore.running_services.clone(),
    )
    .await;
    println!("[bench] natives released");
}

#[tokio::test]
#[ignore = "requires the isolated Podman Machine of the Machine bench"]
async fn machine_bench_enters_the_container_mode() {
    let state = bench_state().await;
    let project = bench_project(&state).await;
    let started = Instant::now();
    let outcome = apply_project_target(&state, &project.id, ProjectTarget::Container(true)).await;
    print_mode_status(&state).await;
    report(&format!("enter {}", project.name), started, outcome);
}

#[tokio::test]
#[ignore = "requires the isolated Podman Machine of the Machine bench"]
async fn machine_bench_switches_the_pod_off() {
    let state = bench_state().await;
    let project = bench_project(&state).await;
    let started = Instant::now();
    let outcome = apply_project_target(&state, &project.id, ProjectTarget::Container(false)).await;
    print_mode_status(&state).await;
    report(&format!("switch off {}", project.name), started, outcome);
}

#[tokio::test]
#[ignore = "requires the isolated Podman Machine of the Machine bench"]
async fn machine_bench_returns_to_native() {
    let state = bench_state().await;
    let project = bench_project(&state).await;
    let started = Instant::now();
    let outcome = match native_switch_plan(&state, &project.id).await {
        Ok((_, plan)) => {
            println!("[bench] plan {plan:?}");
            match apply_native_plan(&state, &project.id, true).await {
                Ok(()) => apply_project_target(&state, &project.id, ProjectTarget::Native).await,
                Err(e) => Err(e),
            }
        }
        Err(e) => Err(e),
    };
    print_mode_status(&state).await;
    report(&format!("return {}", project.name), started, outcome);
}

#[tokio::test]
#[ignore = "requires the isolated Podman Machine of the Machine bench"]
async fn machine_bench_replays_the_launch_pass() {
    // What a launch of the app does to the container workloads, here after
    // the Machine was killed, or after the Podman client changed under it.
    let state = bench_state().await;
    let started = Instant::now();
    let failure = reconcile_container_workloads(&state, ReconcileDriver::Startup).await;
    println!(
        "[bench] launch pass in {:?}: {failure:?}",
        started.elapsed()
    );
    print_mode_status(&state).await;
    if failure.is_some() {
        for line in state.caddy.logs.read().iter() {
            println!("[bench] log caddy {line}");
        }
    }
    if expects_success() {
        assert!(failure.is_none());
    }
}
