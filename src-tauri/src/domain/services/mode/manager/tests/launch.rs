use super::*;

#[sqlx::test]
async fn the_launch_replays_the_copy_a_running_pod_is_still_owed(pool: SqlitePool) {
    // Issue #363: a VM killed under the copy left its token standing,
    // and the Machine brought the pod back with an empty member. The
    // launch that finds it running copies before calling it settled,
    // instead of serving the empty member until the next gesture.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "relaunched", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    let failed = entry_up_to_the_restart()
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(&project.id, "relaunched", &["mariadb12"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(1),
            stdout: String::new(),
            stderr: String::new(),
        }); // the member cannot be saved
    gesture(
        &failed,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect_err("the copy's failure surfaces");
    assert!(copy_due_of(&unit_paths, "relaunched", &project.id).database);

    let pod = projects::resolve_project_pods(
        &pool,
        &unit_paths.reference_dir,
        &unit_paths.php_settings_root,
    )
    .await
    .unwrap()
    .pods
    .remove(0);
    let launch = ScriptedPodman::new()
        .ssh_output(active()) // the pod's service runs
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\nactive\nactive\n".into(),
            stderr: String::new(),
        }) // its members and the network run
        .ssh_output(ok_ssh()) // the database accepts connections
        .ssh_output(volumes_created(&project.id, "relaunched", &["mariadb12"])) // the witnessed volume is the same
        .ssh_output(volumes_created(&project.id, "relaunched", &["mariadb12"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(ok_ssh()) // the native instance holds the database
        .ssh_output(saved()) // the member is saved
        .ssh_output(ok_ssh()); // the native data is loaded into it
    let (emitter, events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let served = crate::domain::services::mode::serving::settle_at_launch(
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
    .expect("the launch copies what the member is owed");
    assert!(served, "the pod was found serving");

    let scripts = scripts_run_in(&launch, "'fadogen-relaunched-db'");
    assert_eq!(
        scripts.len(),
        4,
        "readiness, probe, save, load: {scripts:?}"
    );
    assert_eq!(
        copy_due_of(&unit_paths, "relaunched", &project.id),
        copy_due::CopyDue::default()
    );
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|event| event == crate::shared::constants::events::MODE_DATA_COPY_COMPLETE),
        "{events:?}"
    );
}

#[sqlx::test]
async fn the_launch_loads_a_schema_dump_still_owed_with_no_copy_due(pool: SqlitePool) {
    // A load that failed after its copy consumed the token is retried
    // by the next launch: the load keeps a database with a table, so
    // it runs at every pass rather than behind a copy.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "owed", "12", 3306).await;
    dump_schema(&project);
    claim_port(&pool, &project.id, 20777).await;
    let pod = projects::resolve_project_pod(
        &pool,
        &unit_paths.php_settings_root,
        &unit_paths.reference_dir,
        &project.id,
        true,
        None,
        NativeBuilds::all_served(),
    )
    .await
    .unwrap();
    let launch = ScriptedPodman::new()
        .ssh_output(active()) // the pod's service runs
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\nactive\nactive\n".into(),
            stderr: String::new(),
        }) // its members and the network run
        .ssh_output(ok_ssh()) // the database accepts connections
        .ssh_output(active()) // the load reads the member it runs in
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "loaded\n".into(),
            stderr: String::new(),
        }); // the schema dump goes in
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());

    let served = crate::domain::services::mode::serving::settle_at_launch(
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
    .expect("the launch loads the owed schema");

    assert!(served, "the pod was found serving");
    let scripts = scripts_run_in(&launch, "'fadogen-owed-db'");
    assert_eq!(scripts.len(), 2, "readiness, then the load: {scripts:?}");
    assert!(script_var(&scripts[1], "DUMP").is_some(), "{}", scripts[1]);
}

#[sqlx::test]
async fn the_launch_leaves_a_pod_stopped_by_hand_alone(pool: SqlitePool) {
    // Its stop is kept (ADR 0017): nothing is read past its service,
    // and nothing is owed to it until it runs again.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "stopped", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    let pod = projects::resolve_project_pod(
        &pool,
        &unit_paths.php_settings_root,
        &unit_paths.reference_dir,
        &project.id,
        true,
        None,
        NativeBuilds::all_served(),
    )
    .await
    .unwrap();
    let launch = ScriptedPodman::new().ssh_output(member_is("inactive"));
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());

    let served = crate::domain::services::mode::serving::settle_at_launch(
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
    .unwrap();
    assert!(!served, "a stopped pod is not found serving");

    assert_eq!(
        launch.calls(),
        vec![PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "is-active",
            "fadogen-stopped-pod.service",
        ])]
    );
}
