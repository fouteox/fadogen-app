use super::*;

use crate::domain::projects::model::CreateProjectRequest;
use crate::shared::event_emitter::EventEmitter;
use sqlx::SqlitePool;
use std::sync::Arc;

#[cfg(unix)]
mod ports;

fn test_state(pool: SqlitePool) -> AppState {
    if paths::app_data_dir().is_err() {
        paths::init_test_app_data_dir(tempfile::tempdir().expect("app data").keep());
    }
    let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
    AppState::new(pool, emitter)
}

#[sqlx::test]
async fn a_server_that_does_not_start_turns_octane_off_only_for_a_new_project(pool: SqlitePool) {
    let state = test_state(pool);
    let repo = SqliteProjectRepository::new(state.db.clone());
    for (name, failed, octane) in [
        ("born", FailedStart::TurnsOctaneOff, false),
        ("launched", FailedStart::KeepsOctane, true),
    ] {
        // A native project with Octane on and its pair of ports, on the
        // default PHP version of an app that has none: its server
        // cannot start, offline.
        let tree = tempfile::tempdir().expect("project tree");
        let project = repo
            .create(
                CreateProjectRequest {
                    name: name.into(),
                    path: tree.path().display().to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Native,
                    container_born_on: false,
                    octane: true,
                },
                &format!("https://{name}.dev.localhost"),
                VERSION_DEFAULT,
            )
            .await
            .expect("create project");
        ensure_octane_ports(&repo, &project.id)
            .await
            .expect("ports");
        launch_native_octane(&state, &project, failed).await;
        let after = state
            .projects
            .service
            .get_project(&project.id)
            .await
            .expect("project");
        // The pair is given back either way: the Proxy local renders the
        // project to its PHP-FPM, Octane off or on.
        assert_eq!(after.octane, octane, "{failed:?}");
        assert_eq!(
            (after.octane_port, after.octane_admin_port),
            (None, None),
            "{failed:?}"
        );
        assert!(
            state
                .project_reconciliation_errors
                .read()
                .await
                .contains_key(&project.id),
            "{failed:?} records the failure under the project"
        );
    }
}

#[sqlx::test]
async fn the_frankenphp_a_gesture_needs_is_read_under_the_lock_and_installed_outside(
    pool: SqlitePool,
) {
    let state = test_state(pool);
    let repo = SqliteProjectRepository::new(state.db.clone());

    // A FrankenPHP already installed: the lock is taken at once, and held.
    let installed = repo
        .create(
            CreateProjectRequest {
                name: "installed".into(),
                path: tempfile::tempdir()
                    .expect("tree")
                    .keep()
                    .display()
                    .to_string(),
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane: true,
            },
            "https://installed.dev.localhost",
            "9.91",
        )
        .await
        .expect("create project");
    let binary = crate::domain::services::php::frankenphp::binary_path("9.91").expect("path");
    std::fs::create_dir_all(binary.parent().expect("directory")).expect("directory");
    std::fs::write(&binary, b"").expect("binary");
    let guard = lock_with_frankenphp(&state, FrankenphpNeed::Project(&installed.id))
        .await
        .expect("installed");
    assert!(state.mode_switch_lock.try_lock().is_err());
    drop(guard);

    // A missing one is installed outside the lock: one that cannot be
    // refuses the gesture, and the lock is free again.
    let missing = repo
        .create(
            CreateProjectRequest {
                name: "missing".into(),
                path: tempfile::tempdir()
                    .expect("tree")
                    .keep()
                    .display()
                    .to_string(),
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane: false,
            },
            "https://missing.dev.localhost",
            "9.92",
        )
        .await
        .expect("create project");
    assert!(
        lock_with_frankenphp(&state, FrankenphpNeed::Project(&missing.id))
            .await
            .is_err()
    );
    assert!(state.mode_switch_lock.try_lock().is_ok());

    // A new default is needed only once a native project on the default
    // runs Octane, read when the lock is taken.
    let on_default = repo
        .create(
            CreateProjectRequest {
                name: "default".into(),
                path: tempfile::tempdir()
                    .expect("tree")
                    .keep()
                    .display()
                    .to_string(),
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane: false,
            },
            "https://default.dev.localhost",
            VERSION_DEFAULT,
        )
        .await
        .expect("create project");
    drop(
        lock_with_frankenphp(&state, FrankenphpNeed::NewDefault("9.93"))
            .await
            .expect("no server on the default"),
    );
    repo.set_octane(&on_default.id, true)
        .await
        .expect("set octane");
    assert!(
        lock_with_frankenphp(&state, FrankenphpNeed::NewDefault("9.93"))
            .await
            .is_err()
    );
}

#[sqlx::test]
async fn a_native_project_never_saves_a_php_version_that_is_not_installed(pool: SqlitePool) {
    let state = test_state(pool);
    // A version removed while the change waited outside the locks is
    // not on the host any more when they are taken again.
    let project = SqliteProjectRepository::new(state.db.clone())
        .create(
            CreateProjectRequest {
                name: "moving".into(),
                path: tempfile::tempdir()
                    .expect("tree")
                    .keep()
                    .display()
                    .to_string(),
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane: false,
            },
            "https://moving.dev.localhost",
            VERSION_DEFAULT,
        )
        .await
        .expect("create project");
    let refused =
        crate::commands::projects::persist_php_version(&state, &project.id, "moving", "9.99").await;
    assert!(
        matches!(
            refused,
            Err(crate::error::AppError::Service(
                ServiceError::VersionNotFound { .. }
            ))
        ),
        "{refused:?}"
    );
    assert_eq!(
        state
            .projects
            .service
            .get_project(&project.id)
            .await
            .expect("project")
            .php_version,
        VERSION_DEFAULT
    );
}

#[sqlx::test]
async fn octane_stays_on_when_the_php_fpm_that_would_serve_the_project_cannot_start(
    pool: SqlitePool,
) {
    let state = test_state(pool);
    let repo = SqliteProjectRepository::new(state.db.clone());
    // A native project with Octane on, on a PHP version whose FPM is not
    // installed.
    let project = repo
        .create(
            CreateProjectRequest {
                name: "served".into(),
                path: tempfile::tempdir()
                    .expect("tree")
                    .keep()
                    .display()
                    .to_string(),
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane: true,
            },
            "https://served.dev.localhost",
            "9.97",
        )
        .await
        .expect("create project");
    crate::commands::projects::apply_project_octane(&state, &project.id, false)
        .await
        .expect_err("no PHP-FPM serves the project without its server");
    assert!(
        state
            .projects
            .service
            .get_project(&project.id)
            .await
            .expect("project")
            .octane
    );
}
