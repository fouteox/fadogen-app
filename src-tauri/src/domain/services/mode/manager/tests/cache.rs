use super::*;

/// Gives the project at `path` a Redis cache of its own keys, with the
/// native instance of the same major its copy crosses from.
async fn give_a_native_redis(pool: &SqlitePool, path: &str, app_name: &str) {
    let env = std::path::Path::new(path).join(".env");
    let mut content = std::fs::read_to_string(&env).unwrap();
    content.push_str(&format!(
        "APP_NAME={app_name}\nCACHE_STORE=redis\nREDIS_PORT=6379\n"
    ));
    std::fs::write(&env, content).unwrap();
    crate::domain::services::datastore::repository::register_service(
        pool,
        &crate::domain::services::datastore::model::ServiceVersion::new(
            crate::domain::services::datastore::model::ServiceType::Redis,
            "8",
            "0.0.0",
            "sha",
            6379,
        ),
    )
    .await
    .unwrap();
}

#[sqlx::test]
async fn a_copy_owed_to_a_cache_member_waits_for_it_when_the_receipt_is_current(pool: SqlitePool) {
    // The cache member has a service of its own that no reconciliation
    // reads, whatever the receipt says: its copy waits for it too
    // (issue #204).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "cached", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    give_a_native_redis(&pool, &project.path, "cached").await;

    let first = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // image exists redis
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart the pod service
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(
            &project.id,
            "cached",
            &["mariadb12", "redis8"],
        )) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the database member
        .ssh_output(ok_ssh()) // the native instance holds the database
        .ssh_output(saved()) // the database member is saved
        .ssh_output(ok_ssh()) // the native database is loaded into it
        .ssh_output(member_is("failed")); // the cache member did not start
    let failure = gesture(
        &first,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect_err("the cache's failure surfaces");
    assert!(
        failure.to_string().contains("the member failed to start"),
        "{failure}"
    );
    assert!(
        scripts_run_in(&first, "'fadogen-cached-cache'").is_empty(),
        "no phase runs in a member that did not start"
    );
    assert!(copy_due_of(&unit_paths, "cached", &project.id).cache);

    let second = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // image exists redis
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // start the pod service
        .ssh_output(volumes_created(
            &project.id,
            "cached",
            &["mariadb12", "redis8"],
        )) // the witnessed volumes are the same
        .ssh_output(volumes_created(&project.id, "cached", &["redis8"])) // the volume the copy will land in is witnessed
        .ssh_output(member_is("activating"))
        .ssh_output(active()) // the cache member settled
        .ssh_output(saved()) // the cache member is saved
        .ssh_output(ok_ssh()); // the native keys are loaded into it
    gesture(
        &second,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect("the copy waits, then passes");

    assert_eq!(scripts_run_in(&second, "'fadogen-cached-cache'").len(), 2);
    assert_eq!(
        copy_due_of(&unit_paths, "cached", &project.id),
        copy_due::CopyDue::default()
    );
}

#[sqlx::test]
async fn the_copies_of_a_windows_host_reach_the_native_side_on_the_gateway_address(
    pool: SqlitePool,
) {
    // In the Windows Machine `host.containers.internal` leads nowhere:
    // the database and the cache members read their native instances on
    // the address that reaches the host loopback (ADR 0025).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "ported", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    give_a_native_redis(&pool, &project.path, "ported").await;
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // image exists redis
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart the pod service
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(
            &project.id,
            "ported",
            &["mariadb12", "redis8"],
        )) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the database member
        .ssh_output(ok_ssh()) // the native instance holds the database
        .ssh_output(saved()) // the database member is saved
        .ssh_output(ok_ssh()) // the native database is loaded into it
        .ssh_output(active()) // the copy reads the cache member
        .ssh_output(saved()) // the cache member is saved
        .ssh_output(ok_ssh()); // the native keys are loaded into it
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps::default();

    switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: WINDOWS_X64,
        },
        &project.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect("the gesture succeeds");

    let database = scripts_run_in(&podman, "'fadogen-ported-db'");
    let load = database.last().expect("the database is loaded");
    assert_eq!(
        script_var(load, "GATEWAY").as_deref(),
        Some("192.168.127.254"),
        "{load}"
    );
    let cache = scripts_run_in(&podman, "'fadogen-ported-cache'");
    let load = cache.last().expect("the cache is loaded");
    assert_eq!(
        script_var(load, "GATEWAY").as_deref(),
        Some("192.168.127.254"),
        "{load}"
    );
    for script in database.iter().chain(&cache) {
        assert!(!script.contains("host.containers.internal"), "{script}");
    }
}

#[sqlx::test]
async fn a_member_whose_copy_landed_is_never_copied_over_by_the_retry_of_the_other(
    pool: SqlitePool,
) {
    // One token per member: the database landed and the pod has been
    // writing to it since, so the retry the cache is owed must not
    // carry the native database over it again.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "halfway", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    give_a_native_redis(&pool, &project.path, "halfway").await;

    let first = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // image exists redis
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart the pod service
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(
            &project.id,
            "halfway",
            &["mariadb12", "redis8"],
        )) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(saved()) // the database member is saved
        .ssh_output(ok_ssh()) // the native database is loaded into it
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(1),
            stdout: String::new(),
            stderr: String::new(),
        }); // the cache member cannot be saved
    gesture(
        &first,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect_err("the cache's failure surfaces");
    assert_eq!(
        copy_due_of(&unit_paths, "halfway", &project.id),
        copy_due::CopyDue {
            database: false,
            cache: true
        }
    );
    assert!(
        std::fs::read_dir(&unit_paths.data_backup_dir)
            .is_ok_and(|mut entries| entries.next().is_none()),
        "no backup stands: the token alone remembers the cache"
    );

    let second = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // image exists redis
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // start the pod service
        .ssh_output(volumes_created(
            &project.id,
            "halfway",
            &["mariadb12", "redis8"],
        )) // the witnessed volumes are the same
        .ssh_output(volumes_created(&project.id, "halfway", &["redis8"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(saved()) // the cache member is saved
        .ssh_output(ok_ssh()); // the native keys are loaded into it
    gesture(
        &second,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect("the second gesture succeeds");

    assert!(
        scripts_run_in(&second, "'fadogen-halfway-db'").is_empty(),
        "the database member is left to what the pod wrote"
    );
    assert_eq!(scripts_run_in(&second, "'fadogen-halfway-cache'").len(), 2);
    assert_eq!(
        copy_due_of(&unit_paths, "halfway", &project.id),
        copy_due::CopyDue::default()
    );
}
