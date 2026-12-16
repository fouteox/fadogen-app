use super::*;
use crate::domain::projects::repository::SqliteProjectRepository;
use notify::event::RemoveKind;

#[sqlx::test]
async fn a_delayed_removal_leaves_a_recreated_directory_and_its_row_alone(pool: SqlitePool) {
    let service = ProjectService::new(pool.clone());
    let dir = tempfile::tempdir().unwrap();
    let watched = service
        .create_watched_directory(dir.path().to_str().unwrap())
        .await
        .unwrap();
    let path = dir.path().join("shop");
    std::fs::create_dir(&path).unwrap();
    let project = SqliteProjectRepository::new(pool.clone())
        .create(
            discovered(&path, &watched.id).unwrap(),
            "https://shop.dev.localhost",
            "default",
        )
        .await
        .unwrap();
    std::fs::remove_dir(&path).unwrap();
    let event = Event::new(notify::EventKind::Remove(RemoveKind::Folder)).add_path(path.clone());
    std::fs::create_dir(&path).unwrap();
    let wiring = WatcherWiring {
        emitter: Arc::new(|_: &str, _: serde_json::Value| panic!("unexpected project event")),
        service,
        pool,
        running_fpm: Default::default(),
        caddy_running: Default::default(),
        deleted_cleanup: Arc::new(|| panic!("unexpected cleanup")),
        project_errors: Default::default(),
    };
    handle_fs_event(&wiring, &watched.id, event).await;
    assert_eq!(
        wiring.service.get_project(&project.id).await.unwrap().name,
        "shop"
    );
    assert!(wiring.project_errors.read().await.is_empty());
}
