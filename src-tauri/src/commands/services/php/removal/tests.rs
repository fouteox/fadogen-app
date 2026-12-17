use super::*;
use crate::domain::projects::{DevMode, model::CreateProjectRequest};
use crate::state::ProjectErrorScope;
use std::sync::Arc;

#[sqlx::test]
async fn a_pod_retry_cannot_clear_a_failed_native_pin_reset(pool: sqlx::SqlitePool) {
    let repo = SqliteProjectRepository::new(pool.clone());
    let dir = tempfile::tempdir().unwrap();
    let project = repo
        .create(
            CreateProjectRequest {
                name: "pinned".into(),
                path: dir.path().to_str().unwrap().into(),
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane: false,
            },
            "https://pinned.dev.localhost",
            "8.3",
        )
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER reject_reset BEFORE UPDATE OF php_version ON projects
        BEGIN SELECT RAISE(ABORT, 'cannot reset PHP'); END",
    )
    .execute(&pool)
    .await
    .unwrap();
    let state = AppState::new(pool, Arc::new(|_: &str, _: serde_json::Value| {}));
    let failure = reset_pins(&state, "8.3").await.unwrap_err();
    assert!(failure.contains("cannot reset PHP"), "{failure}");
    assert_eq!(
        repo.get_by_id(&project.id).await.unwrap().php_version,
        "8.3"
    );
    state.clear_project_reconciliation_error(&project.id).await;
    let errors = state.project_reconciliation_errors.read().await;
    assert_eq!(errors[&project.id].scope, ProjectErrorScope::PhpRepair);
}
