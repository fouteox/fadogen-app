use super::*;

use super::super::watchers::reconcile_all_octane_watchers_at;
use crate::domain::services::mode::octane::OctaneServer;

fn server(state: &AppState, id: &str) -> Option<OctaneServer> {
    let watchers = state.projects.octane_watchers.try_read().expect("unlocked");
    watchers.get(id).map(|handle| handle.server())
}
async fn create_project(
    repo: &SqliteProjectRepository,
    path: &std::path::Path,
) -> crate::domain::projects::Project {
    repo.create(
        CreateProjectRequest {
            name: "alpha".into(),
            path: path.display().to_string(),
            watched_directory_id: None,
            mode: DevMode::Container,
            container_born_on: false,
            octane: true,
        },
        "https://alpha.dev.localhost",
        "8.4",
    )
    .await
    .expect("create project")
}
/// Writes the reference copy of alpha's pod file, `enabled` deciding
/// the recorded desired state ([`Install`] present or not, ADR 0017).
fn write_pod_copy(
    reference_dir: &std::path::Path,
    tree: &std::path::Path,
    volume_key: &str,
    enabled: bool,
) {
    let spec = ProjectPodSpec {
        slug: "alpha",
        path: tree.to_str().unwrap(),
        webroot: tree.to_str().unwrap(),
        server: crate::domain::projects::server::ProjectServer::Php,
        application_image: catalog::frankenphp_image("8.4").unwrap(),
        php_config: crate::domain::services::php::model::PhpConfig::default(),
        container_port: 20001,
        enabled,
        octane: true,
        volume_key,
        host: Platform::MACOS_ARM64.pod_host(),
        database: None,
        cache: None,
        typesense: false,
        typesense_member: None,
        s3_endpoint: None,
        garage_member: None,
        reverb: None,
    };
    std::fs::write(
        reference_dir.join(catalog::project_pod_file_name("alpha")),
        catalog::project_pod(&spec).render(),
    )
    .expect("write pod reference copy");
}

#[sqlx::test]
async fn octane_watcher_follows_the_project_mode_flag_and_recorded_state(pool: SqlitePool) {
    // The watcher of a pod runs ONLY with all three conditions met, the
    // PROJECT in Container mode, Octane enabled, project switched on, and
    // is stopped by losing any one of them (ADR 0018, ADR 0025). A native
    // project with Octane on gets one that reloads its own server, where
    // native Octane runs (ADR 0028).
    let state = test_state(pool);
    let tree = tempfile::tempdir().expect("project tree");
    let repo = SqliteProjectRepository::new(state.db.clone());
    let project = create_project(&repo, tree.path()).await;
    let volume_key = projects::volume_key(&project.id).expect("usable id");
    let reference = tempfile::tempdir().expect("reference dir");

    // Recorded ON + Octane + Container: the watcher runs.
    write_pod_copy(reference.path(), tree.path(), &volume_key, true);
    reconcile_octane_watcher_at(&state, &project.id, reference.path())
        .await
        .expect("reconcile");
    assert!(
        state
            .projects
            .octane_watchers
            .read()
            .await
            .contains_key(&project.id),
        "watcher must run for an ON container octane project"
    );

    assert_eq!(server(&state, &project.id), Some(OctaneServer::Pod));

    // The project switched to Native trades it for the watcher of its
    // own server.
    repo.set_mode(&project.id, DevMode::Native)
        .await
        .expect("set mode");
    reconcile_octane_watcher_at(&state, &project.id, reference.path())
        .await
        .expect("reconcile");
    assert_eq!(server(&state, &project.id), Some(OctaneServer::Native));
    // Octane off on a native project: none.
    repo.set_octane(&project.id, false)
        .await
        .expect("set octane");
    reconcile_octane_watcher_at(&state, &project.id, reference.path())
        .await
        .expect("reconcile");
    assert!(state.projects.octane_watchers.read().await.is_empty());
    repo.set_octane(&project.id, true)
        .await
        .expect("set octane");
    repo.set_mode(&project.id, DevMode::Container)
        .await
        .expect("set mode");

    // Recorded OFF: no watcher, even for a container project.
    write_pod_copy(reference.path(), tree.path(), &volume_key, false);
    reconcile_octane_watcher_at(&state, &project.id, reference.path())
        .await
        .expect("reconcile");
    assert!(state.projects.octane_watchers.read().await.is_empty());

    // Recorded ON again but Octane disabled on the row: no watcher.
    write_pod_copy(reference.path(), tree.path(), &volume_key, true);
    repo.set_octane(&project.id, false)
        .await
        .expect("set octane");
    reconcile_octane_watcher_at(&state, &project.id, reference.path())
        .await
        .expect("reconcile");
    assert!(state.projects.octane_watchers.read().await.is_empty());
}

#[sqlx::test]
async fn a_changed_watch_list_rebuilds_the_running_watcher(pool: SqlitePool) {
    // The running callback filters on the entries captured at start: an
    // edited config/octane.php must rebuild the watcher at the next
    // reconciliation, not leave it on the stale list (review of PR #64).
    let state = test_state(pool);
    let tree = tempfile::tempdir().expect("project tree");
    let repo = SqliteProjectRepository::new(state.db.clone());
    let project = create_project(&repo, tree.path()).await;
    let volume_key = projects::volume_key(&project.id).expect("usable id");
    let reference = tempfile::tempdir().expect("reference dir");
    write_pod_copy(reference.path(), tree.path(), &volume_key, true);

    reconcile_octane_watcher_at(&state, &project.id, reference.path())
        .await
        .expect("reconcile");
    {
        let watchers = state.projects.octane_watchers.read().await;
        let handle = watchers.get(&project.id).expect("watcher running");
        assert_eq!(
            handle.watch_entries(),
            crate::domain::services::mode::octane::OCTANE_DEFAULT_WATCH
        );
    }

    std::fs::create_dir(tree.path().join("config")).expect("mkdir config");
    std::fs::write(
        tree.path().join("config/octane.php"),
        "<?php return ['watch' => ['app', 'modules']];\n",
    )
    .expect("write octane config");
    reconcile_octane_watcher_at(&state, &project.id, reference.path())
        .await
        .expect("reconcile");
    let watchers = state.projects.octane_watchers.read().await;
    let handle = watchers.get(&project.id).expect("watcher still running");
    assert_eq!(handle.watch_entries(), ["app", "modules"]);
}

#[sqlx::test]
async fn a_watcher_that_cannot_start_surfaces_instead_of_reporting_octane_live(pool: SqlitePool) {
    // FSEvents can refuse the watch (a vanished tree, an exhausted
    // handle budget): the reconciliation must return the failure so the
    // gesture surfaces it as a retryable error instead of promising
    // save-triggered reloads with no watcher running (review of
    // PR #64).
    let state = test_state(pool);
    let tree = tempfile::tempdir().expect("project tree");
    let repo = SqliteProjectRepository::new(state.db.clone());
    let project = create_project(&repo, &tree.path().join("gone")).await;
    let volume_key = projects::volume_key(&project.id).expect("usable id");
    let reference = tempfile::tempdir().expect("reference dir");
    write_pod_copy(reference.path(), tree.path(), &volume_key, true);

    let outcome = reconcile_octane_watcher_at(&state, &project.id, reference.path()).await;
    assert!(
        matches!(&outcome,Err(ServiceError::InitFailed(detail)) if detail.contains("project watcher")),
        "{outcome:?}"
    );
    assert!(state.projects.octane_watchers.read().await.is_empty());
}

#[sqlx::test]
async fn bulk_reconciliation_moves_the_watcher_of_a_project_gone_native(pool: SqlitePool) {
    // The pod's watcher goes with the pod. A native project with Octane
    // on gets one that reloads its own server where native Octane runs
    // (ADR 0028), and none once Octane is off.
    let state = test_state(pool);
    let tree = tempfile::tempdir().expect("project tree");
    let repo = SqliteProjectRepository::new(state.db.clone());
    let project = create_project(&repo, tree.path()).await;
    let volume_key = projects::volume_key(&project.id).expect("usable id");
    let reference = tempfile::tempdir().expect("reference dir");
    write_pod_copy(reference.path(), tree.path(), &volume_key, true);
    reconcile_octane_watcher_at(&state, &project.id, reference.path())
        .await
        .expect("reconcile");
    assert_eq!(server(&state, &project.id), Some(OctaneServer::Pod));

    repo.set_mode(&project.id, DevMode::Native)
        .await
        .expect("set mode");
    reconcile_all_octane_watchers_at(&state, reference.path()).await;
    assert_eq!(server(&state, &project.id), Some(OctaneServer::Native));

    repo.set_octane(&project.id, false)
        .await
        .expect("set octane");
    reconcile_all_octane_watchers_at(&state, reference.path()).await;
    assert!(state.projects.octane_watchers.read().await.is_empty());
}
