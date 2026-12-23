use super::*;

#[sqlx::test]
async fn entering_the_container_mode_copies_the_project_data_into_its_member(pool: SqlitePool) {
    // The data follows the project (ADR 0025): once the member is
    // active and its identity reconciled, the native instance is dumped
    // into it, the member saved first, the native side only read.
    let scripts = copy_scripts_of_entering(pool, Channel::Machine, Platform::MACOS_ARM64).await;

    assert!(scripts[0].contains("mariadb-dump"));
    assert!(scripts[1].contains("DROP DATABASE IF EXISTS `copied`"));
    assert_eq!(
        script_var(&scripts[1], "GATEWAY").as_deref(),
        Some("host.containers.internal")
    );
}

#[sqlx::test]
async fn the_copy_of_a_linux_host_reaches_the_native_side_through_the_pasta_gateway(
    pool: SqlitePool,
) {
    // On a rootless Linux host `host.containers.internal` leads to the
    // external address, which refuses the loopback services: the copy
    // reads the native instance on the pod's own pasta mapping.
    let scripts = copy_scripts_of_entering(pool, Channel::Local, LINUX_X64).await;

    assert_eq!(
        script_var(&scripts[1], "GATEWAY").as_deref(),
        Some("169.254.1.3"),
        "{}",
        scripts[1]
    );
    assert!(!scripts[1].contains("host.containers.internal"));
}

#[sqlx::test]
async fn a_garage_member_that_fails_to_initialize_holds_no_copy_back(pool: SqlitePool) {
    // The copy needs the identity of the database member and nothing of
    // the Garage member: a member whose initialization fails still lets
    // the project's data in, and only withholds the marker, so the next
    // gesture or launch comes back to it (issue #496).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "stocked", "12", 3306).await;
    let env = std::path::Path::new(&project.path).join(".env");
    let mut contents = std::fs::read_to_string(&env).unwrap();
    contents.push_str(&format!(
        "AWS_ENDPOINT=http://127.0.0.1:3900\nAWS_BUCKET=stocked\nAWS_ACCESS_KEY_ID={}\n",
        crate::domain::services::garage::model::GARAGE_ACCESS_KEY_ID
    ));
    std::fs::write(&env, contents).unwrap();
    claim_port(&pool, &project.id, 20779).await;
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // image exists garage
        .ssh_output(ok_ssh()) // the Garage configuration, through tee
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart the pod service
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(&project.id, "stocked", &["mariadb12"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(ok_ssh()) // the native instance holds the database
        .ssh_output(saved()) // the member is saved
        .ssh_output(ok_ssh()) // the native data is loaded into it
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(3),
            stdout: "failed\n".into(),
            stderr: String::new(),
        }); // the Garage member failed before its initialization
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        native_builds: Some(NativeBuilds {
            garage: false,
            ..NativeBuilds::all_served()
        }),
        ..RecordingProjectSteps::default()
    };

    let failure = switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        },
        &project.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect_err("the failure of the Garage member surfaces");

    assert!(
        failure
            .to_string()
            .contains("Garage member failed before initialization"),
        "{failure}"
    );
    let calls = podman.calls();
    assert_eq!(calls.len(), 15);
    let scripts: Vec<String> = calls
        .iter()
        .filter_map(|call| member_script(call, "'fadogen-stocked-db'"))
        .collect();
    assert_eq!(scripts.len(), 4, "identity, probe, save, then the copy");
    assert!(scripts[3].contains("mariadb-dump"), "the copy ran");
    assert_eq!(
        copy_due_of(&unit_paths, "stocked", &project.id),
        copy_due::CopyDue::default(),
        "the copy landed and consumed its token"
    );
    assert!(
        !projects::has_applied_marker(&unit_paths.reference_dir, "stocked").unwrap(),
        "a pod whose Garage member is not initialized is not applied"
    );
}

#[sqlx::test]
async fn the_schema_dump_is_loaded_after_the_copy_of_the_entering_gesture(pool: SqlitePool) {
    // The copy empties the member and refills it from the native side:
    // a schema loaded before it would be erased by an empty native
    // database (issue #153).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "dumped", "12", 3306).await;
    dump_schema(&project);
    claim_port(&pool, &project.id, 20777).await;
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart the pod service
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(&project.id, "dumped", &["mariadb12"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(ok_ssh()) // the native instance holds the database
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "H4sIAAAAAAAAA+3BMQ==\n".into(),
            stderr: String::new(),
        }) // the member is saved
        .ssh_output(ok_ssh()) // the native data is loaded into it
        .ssh_output(active()) // the load reads the member it runs in
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "loaded\n".into(),
            stderr: String::new(),
        }); // the schema dump goes in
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
            platform: Platform::MACOS_ARM64,
        },
        &project.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect("the gesture succeeds");

    let calls = podman.calls();
    assert_eq!(calls.len(), 14);
    let scripts: Vec<String> = calls
        .iter()
        .filter_map(|call| member_script(call, "'fadogen-dumped-db'"))
        .collect();
    assert_eq!(
        scripts.len(),
        5,
        "identity, probe, save, copy, then the load"
    );
    assert!(scripts[3].contains("mariadb-dump"), "the copy comes first");
    assert!(
        script_var(&scripts[4], "DUMP").is_some(),
        "the load carries the dump: {}",
        scripts[4]
    );
}

#[sqlx::test]
async fn a_gesture_that_copies_nothing_still_loads_an_empty_database(pool: SqlitePool) {
    // The load does not ride on the copy: a project already in the
    // Container mode, its database wiped by hand, gets its schema back
    // from the next gesture that switches it on.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "wiped", "12", 3306).await;
    dump_schema(&project);
    claim_port(&pool, &project.id, 20777).await;
    crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .set_mode(&project.id, DevMode::Container)
        .await
        .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart the pod service
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(active()) // the load reads the member it runs in
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(30),
            stdout: String::new(),
            stderr: "ERROR 1064: CREATE TABLE users".into(),
        }); // the schema dump fails
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps::default();

    let error = switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        },
        &project.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect_err("the failed load surfaces");

    assert_eq!(podman.calls().len(), 9);
    assert!(
        matches!(&error, ServiceError::SchemaLoadFailed { name, .. } if name == "wiped"),
        "{error}"
    );
    assert!(!error.to_string().contains("CREATE TABLE"));
    // The failure does not undo the gesture: the pod is applied, and
    // the project stays in the Container mode.
    assert!(projects::has_applied_marker(&unit_paths.reference_dir, "wiped").unwrap());
    assert_eq!(
        project_mode(&pool, &project.id).await.unwrap(),
        DevMode::Container
    );
    // The page says `migrate:fresh` cannot reload this dump.
    let state = projects::recorded_pod_state(&pool, &project.id, &unit_paths.reference_dir)
        .await
        .unwrap()
        .expect("the pod was deposited");
    assert!(state.carries_schema_dump);
    // A `pg_restore` archive beside it is what Laravel would load, and
    // Fadogen does not: the page says nothing of a load it never does.
    std::fs::write(
        std::path::Path::new(&project.path).join("database/schema/mariadb-schema.dump"),
        "",
    )
    .unwrap();
    let state = projects::recorded_pod_state(&pool, &project.id, &unit_paths.reference_dir)
        .await
        .unwrap()
        .expect("the pod was deposited");
    assert!(!state.carries_schema_dump);
}
