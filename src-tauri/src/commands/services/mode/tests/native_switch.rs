use super::*;

async fn legacy_project(
    pool: SqlitePool,
    tree: &std::path::Path,
) -> (AppState, crate::domain::projects::Project) {
    use crate::domain::services::core::versioned_runtime::RuntimeMetadata;
    // The plan reads the reference copies under the app data directory,
    // set once per process: any empty one holds no pod of this project.
    if paths::app_data_dir().is_err() {
        paths::init_test_app_data_dir(tempfile::tempdir().expect("app data").keep());
    }
    let state = test_state(pool);
    std::fs::write(tree.join(".env"), "").expect("write .env");
    let repo = SqliteProjectRepository::new(state.db.clone());
    let project = repo
        .create(
            CreateProjectRequest {
                name: "legacy".into(),
                path: tree.display().to_string(),
                watched_directory_id: None,
                mode: DevMode::Container,
                container_born_on: false,
                octane: false,
            },
            "https://legacy.dev.localhost",
            "5.6",
        )
        .await
        .expect("create project");
    // Both metadata caches seeded: no network read. 5.6 is listed past
    // its end of life, which no fresh read would change.
    *state.datastore.service.metadata_cache().write().await = Some(ServicesMetadata::default());
    *state.php.service.metadata_cache().write().await = Some(
        [(
            "5.6".to_string(),
            PhpVersionMeta {
                latest: "5.6.40".to_string(),
                filename: "php-5.6.tar.gz".to_string(),
                sha256: "sha".to_string(),
                is_eol: true,
            },
        )]
        .into(),
    );

    (state, project)
}

fn assert_unsupported_php(refused: Result<()>) {
    assert!(
        matches!(
            refused,
            Err(crate::error::AppError::Service(ServiceError::PhpEndOfLifeNatively { ref version }))
                if version == "5.6"
        ),
        "{refused:?}"
    );
}

#[sqlx::test]
async fn a_php_line_with_no_native_build_keeps_the_project_in_its_pod(pool: SqlitePool) {
    // The whole command path, not the plan alone: a Native gesture the
    // developer validated is still refused before anything moves when
    // no PHP-FPM could serve the project, and the project stays in the
    // Container mode it was in (ADR 0025).
    let tree = tempfile::tempdir().expect("project tree");
    let (state, project) = legacy_project(pool, tree.path()).await;
    assert_unsupported_php(set_mode(&state, &project.id, DevMode::Native, true).await);
    let repo = SqliteProjectRepository::new(state.db.clone());
    let after = repo.get_by_id(&project.id).await.expect("read project");
    assert_eq!(after.mode, DevMode::Container);
    assert_eq!(after.php_version, "5.6");
}

#[sqlx::test]
async fn a_native_gesture_waits_for_a_php_removal_in_progress(pool: SqlitePool) {
    // The plan checks the project's PHP line while the project is still
    // a container project, which a removal leaves alone: the gesture
    // reads nothing before the removal that holds the gate is done, so
    // it never commits Native on a line deleted after its plan.
    let tree = tempfile::tempdir().expect("project tree");
    let (state, project) = legacy_project(pool, tree.path()).await;
    let removal = state.php.native_line_gate.write().await;
    let mut operation = std::pin::pin!(set_mode(&state, &project.id, DevMode::Native, true));
    let waiting = tokio::time::timeout(std::time::Duration::from_millis(200), &mut operation).await;
    assert!(waiting.is_err(), "the gesture ran during the removal");
    drop(removal);

    assert_unsupported_php(operation.await);
}

#[sqlx::test]
async fn a_php_version_change_waits_for_a_native_gesture_in_progress(pool: SqlitePool) {
    // A gesture making the project native installs the line its plan
    // read, then writes the mode: a version changed in between would be
    // committed native on a line nothing installed, so the change waits
    // for the gesture that holds the gate.
    let state = test_state(pool);
    let tree = tempfile::tempdir().expect("project tree");
    let project = SqliteProjectRepository::new(state.db.clone())
        .create(
            CreateProjectRequest {
                name: "changing".into(),
                path: tree.path().display().to_string(),
                watched_directory_id: None,
                mode: DevMode::Container,
                container_born_on: false,
                octane: false,
            },
            "https://changing.dev.localhost",
            "8.4",
        )
        .await
        .expect("create project");

    let gesture = state.php.native_line_gate.read().await;
    let mut operation = std::pin::pin!(crate::commands::projects::persist_php_version(
        &state,
        &project.id,
        "changing",
        "8.5"
    ));
    let waiting = tokio::time::timeout(std::time::Duration::from_millis(200), &mut operation).await;
    assert!(waiting.is_err(), "the version changed during the gesture");
    drop(gesture);

    let changed = operation
        .await
        .expect("the change lands once the gesture is done");
    assert_eq!(changed.php_version, "8.5");
}
