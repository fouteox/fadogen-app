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

/// Refusing to remove the only installed PHP version changes nothing, so
/// its PHP-FPM still serves the native projects.
#[cfg(unix)]
#[sqlx::test]
async fn refusing_to_remove_the_only_version_leaves_its_fpm_running(pool: sqlx::SqlitePool) {
    if crate::infra::paths::app_data_dir().is_err() {
        crate::infra::paths::init_test_app_data_dir(tempfile::tempdir().unwrap().keep());
    }
    repository::register_php_version(&pool, "9.92", None, None)
        .await
        .unwrap();
    repository::set_default_php_version(&pool, "9.92")
        .await
        .unwrap();
    let state = AppState::new(pool, Arc::new(|_: &str, _: serde_json::Value| {}));
    // Stands for the PHP-FPM the launch started: a process the app owns.
    let child = std::process::Command::new("sleep")
        .arg("300")
        .spawn()
        .unwrap();
    let pid = child.id();
    state.php.running_fpm.write().await.insert(
        "992".into(),
        crate::domain::services::php::model::RunningFpm { child, pid },
    );

    let refusal = remove_php_version_on(&state, "9.92".into())
        .await
        .unwrap_err();
    assert!(
        refusal.to_string().contains("Cannot remove the last"),
        "control: {refusal}"
    );

    let tracked = state.php.running_fpm.read().await.contains_key("992");
    let alive = crate::infra::pid::process_exists(pid);
    crate::domain::services::php::manager::stop_all_fpm_internal(state.php.running_fpm.clone())
        .await;
    assert_eq!(
        (tracked, alive),
        (true, true),
        "(FPM tracked, FPM process alive) after the refusal"
    );
}
