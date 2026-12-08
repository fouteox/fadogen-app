//! The gestures of the Container mode, driven on the live application state
//! of a disposable hosted Windows runner (issue #233).
//!
//! Every test here is ignored, and refuses to run anywhere but on a hosted
//! runner its workflow opted in: it installs native services, creates the
//! WSL Machine of Podman and deposits Units in it. The runner,
//! `scripts/testing/windows-wsl-bench/code.ps1`, owns everything the app
//! does not do itself: Podman, the Laravel tree, the data on either side,
//! the setting of the drive transport and the reads it quotes.
//!
//! The Container mode stays closed to Windows in every build the app ships:
//! each test opens it for its own process, after the opt-in, through
//! [`engine::WINDOWS_BENCH_PORTAL`]. Each test is one gesture of the app and
//! one process, sharing the app data directory and its database with the
//! next, as two launches of the app would.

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
use crate::domain::services::mode::model::HostWarning;
use crate::infra::podman::Channel;
use crate::shared::event_emitter::EventEmitter;

/// The opt-in every test of this bench requires.
const OPT_IN: &str = "FADOGEN_DISPOSABLE_WINDOWS_BENCH";
/// The app data directory the tests share, as launches of the app would.
const DATA_DIR: &str = "FADOGEN_WINDOWS_BENCH_DATA";
/// The Laravel tree the runner prepared, on a Windows drive.
const PROJECT_PATH: &str = "FADOGEN_WINDOWS_BENCH_PROJECT";
/// The name of the project, which gives its slug and its local domain.
const PROJECT_NAME: &str = "FADOGEN_WINDOWS_BENCH_NAME";
/// The native services to hold, `type:major:port` separated by commas.
const NATIVES: &str = "FADOGEN_WINDOWS_BENCH_NATIVES";
/// The file whose appearance releases the test that holds the natives.
const RELEASE_FILE: &str = "FADOGEN_WINDOWS_BENCH_RELEASE";
/// The transport the runner left the drives on, `9p` or `virtiofs`.
const TRANSPORT: &str = "FADOGEN_WINDOWS_BENCH_TRANSPORT";
/// The PHP line of the project.
const PHP_VERSION: &str = "8.4";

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

/// Refuses any host but a hosted runner its workflow opted in, opens the
/// Container mode to Windows for this process, then builds the application
/// state over the shared app data directory.
async fn bench_state() -> AppState {
    assert_eq!(std::env::var(OPT_IN).as_deref(), Ok("1"));
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted"),
        "this bench only runs on a disposable hosted runner"
    );
    assert!(Platform::current().needs_wsl());
    assert_eq!(Platform::current().podman_channel(), Channel::Machine);
    engine::WINDOWS_BENCH_PORTAL.store(true, std::sync::atomic::Ordering::Relaxed);
    if log::set_logger(&BenchLog).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
    let data = PathBuf::from(required(DATA_DIR));
    std::fs::create_dir_all(&data).expect("app data directory");
    paths::init_test_app_data_dir(data.clone());
    paths::ensure_dirs().expect("app directories");
    // Every launch of the app generates the local CA the main Caddyfile
    // loads, and Caddy refuses a missing root.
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
    crate::domain::services::php::repository::set_default_php_version(&pool, PHP_VERSION)
        .await
        .expect("default PHP version");
    let emitter: EventEmitter = Arc::new(|event: &str, _: serde_json::Value| {
        println!("[bench] event {event}");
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
            PHP_VERSION,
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
        other => panic!("unknown native service {other}"),
    }
}

/// What the polled status of the mode would carry, read where the command
/// reads it, with the host warnings the checks left in the state.
async fn print_mode_status(state: &AppState) {
    let status = get_status(
        &state.podman,
        Platform::current(),
        app_unit_paths().ok().as_ref(),
        &state.caddy.running,
        &state.db,
    )
    .await
    .expect("mode status");
    println!(
        "[bench] status has_container_projects={} has_machine={} machine={:?} podman={:?}",
        status.has_container_projects, status.has_machine, status.machine, status.podman
    );
    for unit in status.units.unwrap_or_default() {
        println!("[bench] unit {unit:?}");
    }
    println!(
        "[bench] user_mode_networking_warning={:?}",
        state.user_mode_networking_warning.read().await
    );
    println!(
        "[bench] drive_transport_warning={:?}",
        state.drive_transport_warning.read().await
    );
}

/// What the Proxy local wrote before it stopped, the only trace of a start
/// that failed.
fn print_proxy_logs(state: &AppState) {
    for line in state.caddy.logs.read().iter() {
        println!("[bench] log caddy {line}");
    }
}

#[tokio::test]
#[ignore = "requires the disposable Windows runner of the code bench"]
async fn windows_bench_detects_an_available_engine() {
    // A real Engine above the floor and a usable WSL 2 answer, and nothing
    // but the portal this process opened blocks the Container mode.
    let state = bench_state().await;
    let status = engine::detect(&state.podman, Platform::current()).await;
    println!("[bench] detect {status:?}");
    assert!(status.installed);
    assert!(status.platform_supported);
    assert_eq!(status.unavailable_reason, None);
    assert!(status.require_available().is_ok());
}

#[tokio::test]
#[ignore = "requires the disposable Windows runner of the code bench"]
async fn windows_bench_starts_the_proxy_local_on_a_held_port() {
    // What a start of the Proxy local tells the user while another program
    // holds port 80, as its text and as the error reaches the interface.
    // The runner only plays it while IIS serves port 80, issue #491.
    let state = bench_state().await;
    let refused = crate::domain::services::caddy::start_caddy_internal(
        state.emitter.clone(),
        &state.db,
        &state.caddy,
    )
    .await
    .expect_err("port 80 is held: the Proxy local must not start");
    println!("[bench] says {refused}");
    let error = crate::error::AppError::from(refused);
    println!(
        "[bench] error {}",
        serde_json::to_string(&error).expect("serialized error")
    );
}

#[tokio::test]
#[ignore = "requires the disposable Windows runner of the code bench"]
async fn windows_bench_holds_the_native_services() {
    // The native side of the bench, installed and started by the app's own
    // services, then held until the runner releases it: the instances belong
    // to this process, as they belong to the running app.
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
#[ignore = "requires the disposable Windows runner of the code bench"]
async fn windows_bench_enters_the_container_mode() {
    // The first project to enter creates the WSL Machine, starts it,
    // deposits the Units over `podman machine ssh`, probes the write and
    // copies the data of the project.
    let state = bench_state().await;
    let project = bench_project(&state).await;
    let started = Instant::now();
    let outcome = apply_project_target(&state, &project.id, ProjectTarget::Container(true)).await;
    println!(
        "[bench] enter {} in {:?}: {outcome:?}",
        project.name,
        started.elapsed()
    );
    print_mode_status(&state).await;
    let entered = bench_project(&state).await;
    println!("[bench] port {:?}", entered.container_port);
    outcome.expect("the project enters the Container mode");
}

#[tokio::test]
#[ignore = "requires the disposable Windows runner of the code bench"]
async fn windows_bench_probes_the_project_write() {
    // The write probe alone, as the gesture runs it before anything moves:
    // the token travels on the standard input of `podman machine ssh`, the
    // member writes it on the drive, and the host compares the bytes it reads
    // back with the token, which no line ending may follow.
    let state = bench_state().await;
    let project = bench_project(&state).await;
    let unit_paths = app_unit_paths().expect("unit paths");
    let pod = projects::resolve_project_pod(
        &state.db,
        &unit_paths.php_settings_root,
        &unit_paths.reference_dir,
        &project.id,
        true,
        None,
        crate::domain::services::mode::native_plan::NativeBuilds::all_served(),
    )
    .await
    .expect("the pod of the project resolves");
    let started = Instant::now();
    let written =
        probe::probe_project_write(&state.podman, Platform::current(), &pod.path, &pod.image).await;
    println!("[bench] probe in {:?}: {written:?}", started.elapsed());
    written.expect("the member writes the exact token into the project");
}

#[tokio::test]
#[ignore = "requires the disposable Windows runner of the code bench"]
async fn windows_bench_reads_the_drive_transport() {
    // The read the status keeps once the Machine runs (#229): a warning over
    // 9p, none over virtiofs, whichever the runner left the drives on.
    let state = bench_state().await;
    let transport = required(TRANSPORT);
    state.refresh_drive_transport_warning().await;
    let warning = state.drive_transport_warning.read().await.clone();
    println!("[bench] transport {transport}: {warning:?}");
    match transport.as_str() {
        "9p" => assert!(matches!(warning, Some(HostWarning::DrivesOver9p { .. }))),
        "virtiofs" => assert_eq!(warning, None),
        other => panic!("unknown transport {other}"),
    }
}

#[tokio::test]
#[ignore = "requires the disposable Windows runner of the code bench"]
async fn windows_bench_replays_the_launch_pass() {
    // What a launch of the app does to the container workloads: the Proxy
    // local, the deposited Units and the pods of the container projects.
    let state = bench_state().await;
    let started = Instant::now();
    let failure = reconcile_container_workloads(&state, ReconcileDriver::Startup).await;
    println!(
        "[bench] launch pass in {:?}: {failure:?}",
        started.elapsed()
    );
    print_mode_status(&state).await;
    if failure.is_some() {
        print_proxy_logs(&state);
    }
    assert!(failure.is_none());
}

#[tokio::test]
#[ignore = "requires the disposable Windows runner of the code bench"]
async fn windows_bench_returns_to_native() {
    let state = bench_state().await;
    let project = bench_project(&state).await;
    let (_, plan) = native_switch_plan(&state, &project.id)
        .await
        .expect("native switch plan");
    println!("[bench] plan {plan:?}");
    let started = Instant::now();
    let copied = apply_native_plan(&state, &project.id, true).await;
    println!(
        "[bench] plan applied in {:?}: {copied:?}",
        started.elapsed()
    );
    copied.expect("the plan and the copy back land");
    let outcome = apply_project_target(&state, &project.id, ProjectTarget::Native).await;
    println!("[bench] return in {:?}: {outcome:?}", started.elapsed());
    print_mode_status(&state).await;
    outcome.expect("the project returns to native");
}
