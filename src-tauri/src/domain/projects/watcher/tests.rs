use super::*;
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::projects::server::ProjectServer;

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
    let wiring = silent_wiring(service, pool);
    handle_fs_event(&wiring, &watched.id, event).await;
    assert_eq!(
        wiring.service.get_project(&project.id).await.unwrap().name,
        "shop"
    );
    assert!(wiring.project_errors.read().await.is_empty());
}

/// The event Linux and macOS send for each directory a disk held when it is
/// unmounted, with what is left of the mount point: the projects stay.
#[sqlx::test]
async fn a_disk_unmounted_under_the_watcher_removes_no_project(pool: SqlitePool) {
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
    let wiring = silent_wiring(service, pool);
    for info in ["unmount", "mount"] {
        let event = Event::new(notify::EventKind::Remove(RemoveKind::Other))
            .add_path(path.clone())
            .set_info(info);
        handle_fs_event(&wiring, &watched.id, event).await;
    }
    wiring.service.get_project(&project.id).await.unwrap();
}

/// A wiring whose every reaction to a project change is a failure.
fn silent_wiring(service: ProjectService, pool: SqlitePool) -> WatcherWiring {
    WatcherWiring {
        emitter: Arc::new(|_: &str, _: serde_json::Value| panic!("unexpected project event")),
        service,
        pool,
        running_fpm: Default::default(),
        caddy_running: Default::default(),
        deleted_cleanup: Arc::new(|| panic!("unexpected cleanup")),
        mode_lock: Default::default(),
        server_changed: Arc::new(|_| panic!("unexpected server change")),
        project_errors: Default::default(),
    }
}

/// A watched directory with its watcher running, and what it reported.
struct Followed {
    wiring: WatcherWiring,
    watched_id: String,
    root: PathBuf,
    _dir: tempfile::TempDir,
    emitted: tokio::sync::mpsc::UnboundedReceiver<(String, serde_json::Value)>,
    changed: Arc<parking_lot::Mutex<Vec<String>>>,
}

impl Followed {
    async fn new(pool: SqlitePool) -> Self {
        crate::infra::paths::init_test_app_data_dir(tempfile::TempDir::new().unwrap().keep());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let service = ProjectService::new(pool.clone());
        let watched = service
            .create_watched_directory(root.to_str().unwrap())
            .await
            .unwrap();
        let (sent, emitted) = tokio::sync::mpsc::unbounded_channel();
        let changed = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let wiring = WatcherWiring {
            emitter: Arc::new(move |name: &str, payload: serde_json::Value| {
                let _ = sent.send((name.to_owned(), payload));
            }),
            service,
            pool,
            running_fpm: Default::default(),
            caddy_running: Default::default(),
            deleted_cleanup: Arc::new(|| Box::pin(async {})),
            mode_lock: Default::default(),
            server_changed: {
                let changed = changed.clone();
                Arc::new(move |id| {
                    changed.lock().push(id);
                    Box::pin(async {})
                })
            },
            project_errors: Default::default(),
        };
        Self {
            wiring,
            watched_id: watched.id,
            root,
            _dir: dir,
            emitted,
            changed,
        }
    }

    /// A project already on the list, with the files given.
    async fn project(&self, name: &str, files: &[(&str, &str)]) -> Project {
        let path = self.root.join(name);
        std::fs::create_dir(&path).unwrap();
        let project = SqliteProjectRepository::new(self.wiring.pool.clone())
            .create(
                discovered(&path, &self.watched_id).unwrap(),
                &format!("https://{name}.dev.localhost"),
                "default",
            )
            .await
            .unwrap();
        for (file, content) in files {
            write(&path.join(file), content);
        }
        project
    }

    fn start(&self) -> WatcherHandle {
        start_directory_watcher(
            self.wiring.clone(),
            self.root.clone(),
            self.watched_id.clone(),
        )
        .unwrap()
    }

    /// The next `name` event about the project at `path`.
    async fn next(&mut self, name: &str, path: &Path) -> Project {
        let wait = async {
            loop {
                let (event, payload) = self.emitted.recv().await.unwrap();
                if event == name && payload["project"]["path"] == path.to_str().unwrap() {
                    let id = payload["project"]["id"].as_str().unwrap().to_owned();
                    return self.wiring.service.get_project(&id).await.unwrap();
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(20), wait)
            .await
            .unwrap_or_else(|_| panic!("no {name} about {}", path.display()))
    }

    async fn quiet(&mut self) -> Vec<String> {
        tokio::time::sleep(SETTLE * 3).await;
        let mut seen = Vec::new();
        while let Ok((event, _)) = self.emitted.try_recv() {
            seen.push(event);
        }
        seen
    }
}

const GO: &str = include_str!("../fixtures/go.mod");

fn write(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

#[sqlx::test]
async fn a_clone_is_identified_once_its_files_arrive(pool: SqlitePool) {
    let mut followed = Followed::new(pool).await;
    let _watcher = followed.start();
    followed.quiet().await;
    let path = followed.root.join("shop");
    std::fs::create_dir_all(path.join(".git")).unwrap();
    let created = followed.next(events::PROJECT_CREATED, &path).await;
    assert_eq!(created.server, ProjectServer::Custom);
    followed.quiet().await;

    write(&path.join("go.mod"), GO);
    let updated = followed.next(events::PROJECT_UPDATED, &path).await;
    assert_eq!(updated.server, ProjectServer::LaravelGo);
    assert_eq!(*followed.changed.lock(), [updated.id]);
}

#[sqlx::test]
async fn a_file_in_a_folder_that_appears_later_is_seen(pool: SqlitePool) {
    let mut followed = Followed::new(pool).await;
    let project = followed.project("shop", &[]).await;
    let _watcher = followed.start();
    followed.quiet().await;
    write(
        &Path::new(&project.path).join("public/index.php"),
        "<?php\n",
    );
    let path = PathBuf::from(&project.path);
    let updated = followed.next(events::PROJECT_UPDATED, &path).await;
    assert_eq!(updated.server, ProjectServer::Php);
}

#[sqlx::test]
async fn files_changed_while_the_app_was_closed_are_read_at_launch(pool: SqlitePool) {
    let mut followed = Followed::new(pool).await;
    let project = followed.project("shop", &[("go.mod", GO)]).await;
    let notes = followed.project("notes", &[("package.json", "{}")]).await;
    assert_eq!(project.server, ProjectServer::Custom);
    let _watcher = followed.start();
    let path = PathBuf::from(&project.path);
    let updated = followed.next(events::PROJECT_UPDATED, &path).await;
    assert_eq!(updated.server, ProjectServer::LaravelGo);
    followed.quiet().await;
    assert_eq!(*followed.changed.lock(), [project.id]);
    let notes = followed
        .wiring
        .service
        .get_project(&notes.id)
        .await
        .unwrap();
    assert_eq!(notes.server, ProjectServer::Custom);
}

#[sqlx::test]
async fn only_the_files_the_app_reads_are_reported(pool: SqlitePool) {
    let mut followed = Followed::new(pool).await;
    let project = followed.project("shop", &[(".env", "A=1\n")]).await;
    let path = PathBuf::from(&project.path);
    let _watcher = followed.start();
    followed.quiet().await;
    // Installing dependencies changes which tools can start. Files within
    // individual dependencies must not invalidate the project list again.
    std::fs::create_dir(path.join("node_modules")).unwrap();
    let installed = followed.next(events::PROJECT_UPDATED, &path).await;
    assert_eq!(installed.id, project.id);
    followed.quiet().await;
    write(&path.join("node_modules/pkg/package.json"), "{}");
    write(&path.join("README.md"), "shop");
    assert_eq!(followed.quiet().await, Vec::<String>::new());

    write(&path.join(".env"), "A=2\n");
    let updated = followed.next(events::PROJECT_UPDATED, &path).await;
    assert_eq!(updated.server, ProjectServer::Custom);
    assert!(followed.changed.lock().is_empty());
}

#[sqlx::test]
async fn a_renamed_project_is_still_followed(pool: SqlitePool) {
    let mut followed = Followed::new(pool).await;
    let project = followed.project("shop", &[]).await;
    let _watcher = followed.start();
    followed.quiet().await;
    let renamed = followed.root.join("boutique");
    std::fs::rename(&project.path, &renamed).unwrap();
    followed.next(events::PROJECT_CREATED, &renamed).await;
    followed.quiet().await;
    write(&renamed.join("go.mod"), GO);
    let updated = followed.next(events::PROJECT_UPDATED, &renamed).await;
    assert_eq!(updated.server, ProjectServer::LaravelGo);
}

#[sqlx::test]
async fn a_manifest_that_no_longer_reads_keeps_the_server(pool: SqlitePool) {
    let mut followed = Followed::new(pool).await;
    let project = followed.project("shop", &[("go.mod", GO)]).await;
    let path = PathBuf::from(&project.path);
    let _watcher = followed.start();
    followed.next(events::PROJECT_UPDATED, &path).await;
    followed.quiet().await;
    write(&path.join("go.mod"), "module shop\n\nrequire (");
    let updated = followed.next(events::PROJECT_UPDATED, &path).await;
    assert_eq!(updated.server, ProjectServer::LaravelGo);
    assert_eq!(followed.changed.lock().len(), 1);
}

#[sqlx::test]
async fn processes_set_by_hand_keep_the_project_custom(pool: SqlitePool) {
    let mut followed = Followed::new(pool.clone()).await;
    let project = followed.project("shop", &[]).await;
    let process = crate::domain::projects::manual::ManualProcess {
        name: "web".into(),
        command: "npm run dev".into(),
        port: None,
        serves_domain: false,
    };
    SqliteProjectRepository::new(pool)
        .save_process(&project.id, None, &process)
        .await
        .unwrap();
    let path = PathBuf::from(&project.path);
    let _watcher = followed.start();
    followed.quiet().await;
    write(&path.join("go.mod"), GO);
    let updated = followed.next(events::PROJECT_UPDATED, &path).await;
    assert_eq!(updated.server, ProjectServer::Custom);
    assert!(followed.changed.lock().is_empty());
}

#[sqlx::test]
async fn root_php_index_changes_visibility_without_replacing_the_project(pool: SqlitePool) {
    let mut followed = Followed::new(pool).await;
    let project = followed.project("shop", &[]).await;
    let path = PathBuf::from(&project.path);
    let _watcher = followed.start();
    followed.quiet().await;
    assert!(followed.wiring.service.list_entries().await.unwrap()[0].unrecognized);
    write(&path.join("index.php"), "<?php");
    let updated = followed.next(events::PROJECT_UPDATED, &path).await;
    assert_eq!(updated.server, ProjectServer::Php);
    assert!(!followed.wiring.service.list_entries().await.unwrap()[0].unrecognized);
    followed.quiet().await;
    std::fs::remove_file(path.join("index.php")).unwrap();
    let updated = followed.next(events::PROJECT_UPDATED, &path).await;
    assert_eq!(updated.id, project.id);
    assert!(followed.wiring.service.list_entries().await.unwrap()[0].unrecognized);
}
