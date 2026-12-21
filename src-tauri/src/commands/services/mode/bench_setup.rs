//! Shared setup after the platform bench has verified its disposable host.

use std::path::PathBuf;
use std::sync::Arc;

use crate::AppState;
use crate::domain::projects::model::CreateProjectRequest;
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::projects::{DevMode, Project};
use crate::infra::paths;
use crate::shared::event_emitter::EventEmitter;

pub(super) const DEFAULT_PHP: &str = "8.4";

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

pub(super) fn required(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} must be set by the runner"))
}

pub(super) async fn open_state(data: PathBuf) -> AppState {
    if log::set_logger(&BenchLog).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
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
    crate::domain::services::php::repository::set_default_php_version(&pool, DEFAULT_PHP)
        .await
        .expect("default PHP version");
    let emitter: EventEmitter = Arc::new(|event: &str, _: serde_json::Value| {
        println!("[bench] event {event}");
    });
    AppState::new(pool, emitter)
}

/// The project of the bench, created native on its first use, as a project
/// detected in a watched directory is.
pub(super) async fn load_project(
    pool: &sqlx::SqlitePool,
    name: String,
    path: String,
    php: &str,
    octane: bool,
) -> Project {
    let repository = SqliteProjectRepository::new(pool.clone());
    if let Some(project) = repository.get_by_path(&path).await.expect("projects") {
        return project;
    }
    let url = format!("https://{name}.dev.localhost");
    repository
        .create(
            CreateProjectRequest {
                name,
                path,
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane,
            },
            &url,
            php,
        )
        .await
        .expect("create the bench project")
}

#[sqlx::test]
async fn reopening_the_same_tree_preserves_the_original_project(pool: sqlx::SqlitePool) {
    let tree = tempfile::tempdir().unwrap();
    std::fs::write(tree.path().join("artisan"), b"<?php").unwrap();
    let path = tree.path().to_str().unwrap().to_owned();
    let first = load_project(&pool, "alpha".into(), path.clone(), "8.6", true).await;
    let reopened = load_project(&pool, "beta".into(), path, DEFAULT_PHP, false).await;

    assert_eq!(reopened.id, first.id);
    assert_eq!(reopened.name, "alpha");
    assert_eq!(reopened.php_version, "8.6");
    assert!(reopened.octane);
    assert_eq!(reopened.mode, DevMode::Native);
    assert_eq!(
        reopened.server,
        crate::domain::projects::server::ProjectServer::Php
    );
}
