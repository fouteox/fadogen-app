//! The gestures of the Container mode, driven on the live application state
//! of a disposable Linux VM (issue #192).
//!
//! Every test here is ignored, and refuses to run anywhere but on a VM its
//! runner marked: it installs native services, turns the linger of the user
//! on and deposits Units in the real Quadlet directory of the host. The
//! runner, `scripts/testing/bench-linux-code.sh`, owns everything the app
//! does not do itself: the Laravel tree, the data on either side and the
//! reads of systemd and Podman that the note quotes.
//!
//! Each test is one gesture of the app and one process, sharing the app data
//! directory and its database with the next, as two launches of the app
//! would. Main keeps the portal closed to Linux, so the runner opens it in
//! the VM's own copy of the tree between the first test and the others.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use super::*;
use crate::commands::lifecycle::{ReconcileDriver, reconcile_container_workloads};
use crate::domain::projects::model::CreateProjectRequest;
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::services::datastore::model::ServiceType;
use crate::domain::services::datastore::repository as datastore_repository;
use crate::domain::services::mode::engine::{self, ContainerModeBlocker};
use crate::infra::podman::{Channel, PodmanPort};
use crate::shared::event_emitter::EventEmitter;

/// The opt-in every test of this bench requires.
const OPT_IN: &str = "FADOGEN_DISPOSABLE_LINUX_BENCH";
/// The file the runner leaves on the VM it cloned for the bench.
const VM_MARKER: &str = "/etc/fadogen-bench-vm";
/// A directory of root the runner creates, which the host user cannot write
/// into.
const FOREIGN_TREE: &str = "/srv/fadogen-bench-foreign";
/// The app data directory the tests share, as launches of the app would.
const DATA_DIR: &str = "FADOGEN_LINUX_BENCH_DATA";
/// The Laravel tree the runner prepared.
const PROJECT_PATH: &str = "FADOGEN_LINUX_BENCH_PROJECT";
/// The name of the project, which gives its slug and its local domain.
const PROJECT_NAME: &str = "FADOGEN_LINUX_BENCH_NAME";
/// The native services to hold, `type:major:port` separated by commas.
const NATIVES: &str = "FADOGEN_LINUX_BENCH_NATIVES";
/// The file whose appearance releases the test that holds the natives.
const RELEASE_FILE: &str = "FADOGEN_LINUX_BENCH_RELEASE";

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

/// Refuses any host but the marked VM, then builds the application state
/// over the shared app data directory.
async fn bench_state() -> AppState {
    assert_eq!(std::env::var(OPT_IN).as_deref(), Ok("1"));
    assert!(
        std::path::Path::new(VM_MARKER).exists(),
        "this bench only runs on the VM its runner marked with {VM_MARKER}"
    );
    assert_eq!(Platform::current().podman_channel(), Channel::Local);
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
    // The default PHP the onboarding of the app records: the main Caddyfile
    // of the Proxy local is rendered from it.
    crate::domain::services::php::repository::set_default_php_version(&pool, "8.4")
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

/// What the polled status of the mode would carry, read where the command
/// reads it.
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
        "[bench] linger_warning={:?}",
        state.linger_warning.read().await
    );
    println!(
        "[bench] network_online_warning={:?}",
        state.network_online_warning.read().await
    );
}

#[tokio::test]
#[ignore = "requires the disposable Linux VM of the code bench"]
async fn linux_bench_main_keeps_the_portal_closed() {
    // Run on the untouched tree: a real Engine above the floor answers, and
    // the platform alone refuses the Container mode.
    let state = bench_state().await;
    let status = engine::detect(&state.podman, Platform::current()).await;
    println!("[bench] detect {status:?}");
    assert!(status.installed);
    assert!(!status.platform_supported);
    assert_eq!(
        status.unavailable_reason,
        Some(ContainerModeBlocker::PlatformUnsupported)
    );
    let project = bench_project(&state).await;
    let refused = apply_project_target(&state, &project.id, ProjectTarget::Container(true)).await;
    println!("[bench] gesture on the closed portal: {refused:?}");
    assert!(refused.is_err());
    let listing = state
        .podman
        .ssh(&["ls", "-A", units::quadlet_dir(Channel::Local)], None)
        .await
        .expect("quadlet directory listing");
    println!("[bench] quadlet directory after the refusal: {listing:?}");
    assert!(listing.stdout.trim().is_empty());
}

#[tokio::test]
#[ignore = "requires the disposable Linux VM of the code bench"]
async fn linux_bench_holds_the_native_services() {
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
#[ignore = "requires the disposable Linux VM of the code bench"]
async fn linux_bench_enters_the_container_mode() {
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
    outcome.expect("the project enters the Container mode");
}

#[tokio::test]
#[ignore = "requires the disposable Linux VM of the code bench"]
async fn linux_bench_returns_to_native() {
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

#[tokio::test]
#[ignore = "requires the disposable Linux VM of the code bench"]
async fn linux_bench_replays_the_launch_pass() {
    // What a launch of the app does to the container workloads, here after
    // a reboot of the VM: the runner compares the start time of the pod on
    // either side of it.
    let state = bench_state().await;
    let started = Instant::now();
    let failure = reconcile_container_workloads(&state, ReconcileDriver::Startup).await;
    println!(
        "[bench] launch pass in {:?}: {failure:?}",
        started.elapsed()
    );
    print_mode_status(&state).await;
    assert!(failure.is_none());
}

#[tokio::test]
#[ignore = "requires the disposable Linux VM of the code bench"]
async fn linux_bench_probes_the_project_write() {
    // The write probe alone, as the gesture runs it before anything moves:
    // the user of the PHP member and the relabel of its mount, on the tree
    // of the project, then on a tree the host user cannot write into.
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
    )
    .await
    .expect("the pod of the project resolves");
    let started = Instant::now();
    let written = probe::probe_project_write(&state.podman, &pod.path, &pod.image).await;
    println!("[bench] probe in {:?}: {written:?}", started.elapsed());
    let refused = probe::probe_project_write(
        &state.podman,
        std::path::Path::new(FOREIGN_TREE),
        &pod.image,
    )
    .await;
    println!("[bench] probe of a tree the user does not own: {refused:?}");
    written.expect("the member can write into the project");
    assert!(refused.is_err());
}
