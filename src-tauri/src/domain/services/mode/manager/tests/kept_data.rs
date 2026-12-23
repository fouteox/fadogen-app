//! What a copy never destroys: the rows a pod wrote since the copy it is
//! owed failed, and the database of the native side.

use super::*;

/// A project whose entry failed before its copy, its pod serving since.
async fn serving_without_its_data(
    pool: &SqlitePool,
    unit_paths: &UnitPaths,
    slug: &str,
) -> (crate::domain::projects::Project, projects::ProjectPod) {
    let project = project_with_a_native_mariadb(pool, slug, "12", 3306).await;
    claim_port(pool, &project.id, 20777).await;
    enter_and_fail_the_reconciliation(pool, unit_paths, &project.id).await;
    let pod = pod_of(pool, unit_paths, &project.id).await;
    (project, pod)
}

async fn pod_of(
    pool: &SqlitePool,
    unit_paths: &UnitPaths,
    project_id: &str,
) -> projects::ProjectPod {
    projects::resolve_project_pod(
        pool,
        &unit_paths.php_settings_root,
        &unit_paths.reference_dir,
        project_id,
        true,
        None,
        NativeBuilds::all_served(),
    )
    .await
    .unwrap()
}

/// An entry whose data crossed into the member.
async fn enter_with_its_data(
    pool: &SqlitePool,
    unit_paths: &UnitPaths,
    project_id: &str,
    slug: &str,
) {
    let podman = entry_up_to_the_restart()
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(project_id, slug, &["mariadb12"]))
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(ok_ssh()) // the native instance holds the database
        .ssh_output(saved()) // the member is saved
        .ssh_output(ok_ssh()); // the native data is loaded into it
    gesture(
        &podman,
        pool,
        unit_paths,
        project_id,
        ProjectTarget::Container(true),
    )
    .await
    .expect("the entry copies");
}

/// The way back of a member that runs, its data loaded natively.
fn way_back(project_id: &str, slug: &str) -> ScriptedPodman {
    ScriptedPodman::new()
        .ssh_output(volumes_created(project_id, slug, &["mariadb12"])) // the witnessed volume is the same
        .ssh_output(active()) // the member runs
        .ssh_output(saved()) // the native database is saved
        .ssh_output(ok_ssh()) // the member's data replaces it
}

#[sqlx::test]
async fn a_launch_leaves_the_rows_the_pod_wrote_since_the_copy_that_failed(pool: SqlitePool) {
    let (_unit_dir, unit_paths) = test_unit_paths();
    let (project, pod) = serving_without_its_data(&pool, &unit_paths, "written").await;
    let launch = ScriptedPodman::new()
        .ssh_output(active()) // the pod's service runs
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\nactive\nactive\n".into(),
            stderr: String::new(),
        }) // its members and the network run
        .ssh_output(ok_ssh()) // the database accepts connections
        .ssh_output(volumes_created(&project.id, "written", &["mariadb12"])) // the volume is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(exited(data_copy::TARGET_FILLED)); // the pod migrated since
    let (emitter, events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());

    let settled = crate::domain::services::mode::serving::settle_at_launch(
        &ModeHandles {
            podman: &launch,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        },
        &pod,
    )
    .await
    .expect("a copy held is not a failure of the launch");

    assert!(!settled, "the pod is still owed the developer's choice");
    assert!(emptied_databases(&launch, "written").is_empty());
    assert!(copy_due_of(&unit_paths, "written", &project.id).database);
    assert!(events.lock().unwrap().is_empty(), "no copy ran");
}

#[sqlx::test]
async fn a_switch_on_holds_the_copy_and_the_developers_request_replaces(pool: SqlitePool) {
    // Switching the pod off and on again asks for no copy. The request
    // does, and what the pod held is kept beside.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let (project, _) = serving_without_its_data(&pool, &unit_paths, "asked").await;
    let switched_on = entry_up_to_the_restart()
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(&project.id, "asked", &["mariadb12"]))
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(exited(data_copy::TARGET_FILLED)); // the pod migrated since
    gesture(
        &switched_on,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect("the pod is on");
    assert!(emptied_databases(&switched_on, "asked").is_empty());
    assert!(copy_due_of(&unit_paths, "asked", &project.id).database);

    let requested = entry_up_to_the_restart()
        .ssh_output(volumes_created(&project.id, "asked", &["mariadb12"])) // the witnessed volume is the same
        .ssh_output(volumes_created(&project.id, "asked", &["mariadb12"])) // and witnessed again
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(ok_ssh()) // the native instance holds the database
        .ssh_output(saved()) // the member is saved
        .ssh_output(ok_ssh()); // the native data is loaded into it
    gesture(
        &requested,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::ContainerWithItsData,
    )
    .await
    .expect("the requested copy lands");
    assert_eq!(emptied_databases(&requested, "asked").len(), 1);
    assert_eq!(
        copy_due_of(&unit_paths, "asked", &project.id),
        copy_due::CopyDue::default()
    );
    assert_eq!(replaced_backups(&unit_paths).len(), 1);
    assert!(standing_backups(&unit_paths).is_empty());
}

#[sqlx::test]
async fn a_pod_told_to_keep_its_data_is_owed_nothing_and_brings_it_back(pool: SqlitePool) {
    let (_unit_dir, unit_paths) = test_unit_paths();
    let (project, pod) = serving_without_its_data(&pool, &unit_paths, "keeping").await;
    // What a load that failed left of the member before it.
    std::fs::create_dir_all(&unit_paths.data_backup_dir).unwrap();
    std::fs::write(
        unit_paths.data_backup_dir.join(format!(
            "fadogen-keeping-{}-mariadb12-data.to-container.sql.gz",
            pod.volume_key
        )),
        b"gzip",
    )
    .unwrap();
    let podman =
        ScriptedPodman::new().ssh_output(volumes_created(&project.id, "keeping", &["mariadb12"]));

    data_copy::keep_member_data(&podman, &pod, &unit_paths)
        .await
        .unwrap();

    assert_eq!(podman.calls().len(), 1, "the volume alone is read");
    assert_eq!(
        copy_due_of(&unit_paths, "keeping", &project.id),
        copy_due::CopyDue::default()
    );
    assert!(standing_backups(&unit_paths).is_empty());
    assert_eq!(replaced_backups(&unit_paths).len(), 1);

    // The member now holds the project's data, so the way back copies it.
    let back = way_back(&project.id, "keeping");
    copy_back(&back, &pool, &unit_paths, &project.id, &["mariadb-12"])
        .await
        .unwrap();
    assert_eq!(emptied_databases(&back, "keeping").len(), 1);
}

#[sqlx::test]
async fn the_way_back_keeps_the_native_database_it_replaces(pool: SqlitePool) {
    // The native side may have been written since: by the project itself
    // before it left, or by another one naming the same database.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "homonym", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    enter_with_its_data(&pool, &unit_paths, &project.id, "homonym").await;

    let back = way_back(&project.id, "homonym");
    copy_back(&back, &pool, &unit_paths, &project.id, &["mariadb-12"])
        .await
        .unwrap();

    assert_eq!(emptied_databases(&back, "homonym").len(), 1);
    let kept = replaced_backups(&unit_paths);
    assert!(
        kept.iter().any(|name| name.contains(".to-native.")),
        "{kept:?}"
    );
}

#[sqlx::test]
async fn the_plan_reads_the_databases_of_the_other_native_projects(pool: SqlitePool) {
    let (_unit_dir, unit_paths) = test_unit_paths();
    let blog = project_with_a_native_mariadb(&pool, "blog", "12", 3306).await;
    let podded = project_with_a_native_database(
        &pool,
        "podded",
        "pgsql",
        crate::domain::services::datastore::model::ServiceType::PostgreSQL,
        "17",
        5432,
    )
    .await;
    let project = create_project(&pool, "homecoming", "8.4").await;
    crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .set_mode(&podded.id, DevMode::Container)
        .await
        .unwrap();

    let inputs = projects::native_plan_inputs(&pool, &unit_paths.reference_dir, &project.id)
        .await
        .unwrap();

    assert_eq!(
        inputs.neighbours,
        vec![
            crate::domain::services::mode::native_plan::NeighbourDatabase {
                project: blog.name,
                engine: crate::domain::units::catalog::DatabaseEngine::MariaDb,
                port: 3306,
                database: "blog".into(),
            }
        ],
        "a project in its pod writes to its own member"
    );
}

#[sqlx::test]
async fn the_way_back_never_reaches_an_instance_fadogen_does_not_run(pool: SqlitePool) {
    // Installed and stopped, its port may be held by a server that is not
    // ours, whose database of that name the copy would empty.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "foreign", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    enter_with_its_data(&pool, &unit_paths, &project.id, "foreign").await;

    let back =
        ScriptedPodman::new().ssh_output(volumes_created(&project.id, "foreign", &["mariadb12"]));
    let refused = copy_back(&back, &pool, &unit_paths, &project.id, &["redis-8"]).await;

    assert!(
        matches!(&refused, Err(ServiceError::NotRunning(id)) if id == "mariadb-12"),
        "{refused:?}"
    );
    assert_eq!(back.calls().len(), 1, "nothing ran in the member");
}

#[sqlx::test]
async fn a_project_already_native_is_never_copied_back_again(pool: SqlitePool) {
    // Two ways back overlap: the first one lands and the project writes to
    // its native instance, which the second one would then replace.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "twice", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    enter_with_its_data(&pool, &unit_paths, &project.id, "twice").await;
    crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .set_mode(&project.id, DevMode::Native)
        .await
        .unwrap();

    let second = ScriptedPodman::new();
    copy_back(&second, &pool, &unit_paths, &project.id, &["mariadb-12"])
        .await
        .unwrap();

    assert!(second.calls().is_empty());
}
