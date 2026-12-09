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
//! would.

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
/// The PHP version of the project, 8.4 when the runner sets none.
const PROJECT_PHP: &str = "FADOGEN_LINUX_BENCH_PHP";
/// `1` when Octane serves the project, as its Octane setting records.
const PROJECT_OCTANE: &str = "FADOGEN_LINUX_BENCH_OCTANE";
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
                octane: std::env::var(PROJECT_OCTANE).is_ok_and(|octane| octane == "1"),
            },
            &format!("https://{name}.dev.localhost"),
            &std::env::var(PROJECT_PHP).unwrap_or_else(|_| "8.4".into()),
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
async fn linux_bench_detects_an_available_engine() {
    // A real Engine above the floor answers, and nothing blocks the
    // Container mode on this platform.
    let state = bench_state().await;
    let status = engine::detect(&state.podman, Platform::current()).await;
    println!("[bench] detect {status:?}");
    assert!(status.installed);
    assert!(status.platform_supported);
    assert_eq!(status.unavailable_reason, None);
    assert!(status.require_available().is_ok());
}

#[tokio::test]
#[ignore = "requires the disposable Linux VM of the code bench"]
async fn linux_bench_holds_the_native_services() {
    // The native side of the bench, installed and started by the app's own
    // services, then held until the runner releases it: the instances belong
    // to this process, as they belong to the running app.
    let state = bench_state().await;
    // 8.4 for most projects, and 8.6, the newest line, for the one that
    // makes its round trip on it: its seed runs natively, then the bench
    // removes this build while the project runs in its pod, and the plan of
    // its way back installs it again.
    for version in ["8.4", "8.6"] {
        if !crate::domain::services::php::manager::is_version_installed(version) {
            let started = Instant::now();
            state
                .php
                .service
                .download_version(&state.emitter, version)
                .await
                .unwrap_or_else(|e| panic!("native PHP {version}: {e}"));
            println!("[bench] php {version} installed in {:?}", started.elapsed());
        }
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
async fn linux_bench_removes_the_native_php_of_the_project() {
    // A developer who removes the native build of the line a container
    // project runs: the project keeps its line, which its pod still serves,
    // and its way back has to install the build again (ADR 0025).
    let state = bench_state().await;
    let project = bench_project(&state).await;
    let version = project.php_version.clone();
    let removed = state
        .php
        .service
        .remove_version(&version, &state.caddy.running)
        .await;
    println!(
        "[bench] native php {version} removed: {}",
        removed
            .as_ref()
            .map_or_else(|e| e.to_string(), |_| "ok".into())
    );
    removed.expect("the native PHP of the project is removed");
    let after = bench_project(&state).await;
    println!(
        "[bench] project after the removal: php {}, {:?}",
        after.php_version, after.mode
    );
    assert_eq!(after.php_version, version);
    assert_eq!(after.mode, DevMode::Container);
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
async fn linux_bench_reloads_octane() {
    // The gesture the native watcher drives on a save (ADR 0018), on the
    // pod the enter test above started.
    let state = bench_state().await;
    let project = bench_project(&state).await;
    let slug = crate::domain::services::mode::projects::slug_from_local_url(&project)
        .expect("the slug of the bench project");
    let started = Instant::now();
    let outcome = crate::domain::services::mode::octane::reload_octane(
        &state.podman,
        Platform::current(),
        &slug,
        std::path::Path::new(&project.path),
    )
    .await;
    println!(
        "[bench] octane reload in {:?}: {outcome:?}",
        started.elapsed()
    );
    outcome.expect("octane:reload in the PHP member");
}

#[tokio::test]
#[ignore = "requires the disposable Linux VM of the code bench"]
async fn linux_bench_holds_native_octane() {
    // A launch of the app with the project back in the Native mode, Octane
    // on (ADR 0028): its server starts on the FrankenPHP of its version,
    // freeing its ports from the one the gesture before left behind, and
    // the watcher of ADR 0018 reloads it on saves. Both belong to this
    // process, as they belong to the running app, until the runner
    // releases them.
    let state = bench_state().await;
    let project = bench_project(&state).await;
    let started = Instant::now();
    crate::commands::services::native_octane::start_all_native_octane(&state).await;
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
    let reference_dir = app_unit_paths().expect("unit paths").reference_dir;
    reconcile_octane_watcher_at(&state, &project.id, &reference_dir)
        .await
        .expect("the watcher of the native server");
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
    let release = PathBuf::from(required(RELEASE_FILE));
    while !release.exists() {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    state.projects.octane_watchers.write().await.clear();
    state.projects.native_octane.stop_all().await;
    println!("[bench] native octane stopped");
}

/// The Octane gesture of the project page on the bench project.
async fn set_bench_octane(octane: bool) {
    let state = bench_state().await;
    let project = bench_project(&state).await;
    let started = Instant::now();
    let outcome =
        crate::commands::projects::apply_project_octane(&state, &project.id, octane).await;
    println!(
        "[bench] octane {} in {:?}: {:?}",
        if octane { "on" } else { "off" },
        started.elapsed(),
        outcome.as_ref().map(|project| project.octane)
    );
    outcome.expect("the Octane gesture lands");
    println!(
        "[bench] native server {:?}",
        state.projects.native_octane.state(&project.id)
    );
}

#[tokio::test]
#[ignore = "requires the disposable Linux VM of the code bench"]
async fn linux_bench_turns_octane_off() {
    // The project falls back to the PHP-FPM of its version, which the app
    // keeps running for every native project.
    set_bench_octane(false).await;
    let state = bench_state().await;
    let project = bench_project(&state).await;
    php::start_fpm_internal(&project.php_version, state.php.running_fpm.clone())
        .await
        .expect("the FPM of the project");
}

#[tokio::test]
#[ignore = "requires the disposable Linux VM of the code bench"]
async fn linux_bench_turns_octane_on() {
    set_bench_octane(true).await;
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
    if failure.is_some() {
        print_proxy_logs(&state);
    }
    assert!(failure.is_none());
}

/// What the Proxy local wrote before it stopped, the only trace of a start
/// that failed.
fn print_proxy_logs(state: &AppState) {
    for line in state.caddy.logs.read().iter() {
        println!("[bench] log caddy {line}");
    }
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
        crate::domain::services::mode::native_plan::NativeBuilds::all_served(),
    )
    .await
    .expect("the pod of the project resolves");
    let started = Instant::now();
    let written =
        probe::probe_project_write(&state.podman, Platform::current(), &pod.path, &pod.image).await;
    println!("[bench] probe in {:?}: {written:?}", started.elapsed());
    let refused = probe::probe_project_write(
        &state.podman,
        Platform::current(),
        std::path::Path::new(FOREIGN_TREE),
        &pod.image,
    )
    .await;
    println!("[bench] probe of a tree the user does not own: {refused:?}");
    written.expect("the member can write into the project");
    assert!(refused.is_err());
}

/// What a request gets from the PHP member of the project pod, through the
/// gateway pasta maps to the host loopback: curl's exit code and the HTTP
/// status it read.
#[cfg(unix)]
fn request_from_the_pod(args: &[&str]) -> (Option<i32>, String) {
    let member = format!("fadogen-{}-php", required(PROJECT_NAME));
    let output = std::process::Command::new("podman")
        .args(["exec", &member, "curl", "-s", "-m", "5", "-o", "/dev/null"])
        .args(["-w", "%{http_code}"])
        .args(args)
        .output()
        .expect("podman exec");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "requires the disposable Linux VM of the code bench"]
async fn linux_bench_keeps_the_admin_api_from_the_pod() {
    // Issue #313: the Proxy local the launch pass started listens for its
    // admin API on a socket file, which no pod reaches, and still reloads
    // through it.
    let _state = bench_state().await;

    let socket = paths::caddy_admin_socket_path().expect("socket path");
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(&socket)
            .expect("the admin socket")
            .permissions(),
    ) & 0o777;
    println!("[bench] admin socket {} mode {mode:o}", socket.display());
    // The witness: the same member reaches the same Caddy through the same
    // gateway on its HTTP port, so a silent admin port is not a dead gateway.
    let host = format!("Host: {}.dev.localhost", required(PROJECT_NAME));
    let witness = request_from_the_pod(&["-H", &host, "http://169.254.1.3/"]);
    println!("[bench] admin witness, HTTP port from the pod: {witness:?}");
    let read = request_from_the_pod(&["http://169.254.1.3:2019/config/"]);
    println!("[bench] admin read from the pod: {read:?}");
    let forged = ["-H", "Host: localhost:2019"];
    let forged_read =
        request_from_the_pod(&[&forged[..], &["http://169.254.1.3:2019/config/"]].concat());
    println!("[bench] admin read from the pod, Host forged: {forged_read:?}");
    let load = request_from_the_pod(
        &[
            &forged[..],
            &[
                "-X",
                "POST",
                "-H",
                "Content-Type: text/caddyfile",
                "--data-binary",
                ":8099\nrespond pwned",
                "http://169.254.1.3:2019/load",
            ],
        ]
        .concat(),
    );
    println!("[bench] admin load from the pod, Host forged: {load:?}");
    let reloaded = crate::domain::services::caddy::reload_caddy_internal().await;
    println!("[bench] reload through the socket: {reloaded:?}");

    assert_eq!(mode, 0o600);
    assert_eq!(witness.0, Some(0));
    assert_ne!(witness.1, "000");
    // No HTTP answer at all, whether pasta refuses the connection or closes
    // it: a 403 would still be the API answering.
    for (code, status) in [read, forged_read, load] {
        assert_ne!(code, Some(0));
        assert_eq!(status, "000");
    }
    assert!(reloaded.is_ok());
}
