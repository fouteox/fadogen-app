use super::*;

#[sqlx::test]
async fn a_project_already_in_the_container_mode_never_copies_over_its_member(pool: SqlitePool) {
    // The data crosses at the switch, not at every gesture (ADR 0025):
    // switching a container project back on, or redepositing it, must
    // not overwrite the volume it has been writing to with whatever the
    // native instance still holds.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "settled", "12", 3306).await;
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
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\n".into(),
            stderr: String::new(),
        }) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()); // the identity SQL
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

    // An unscripted call would panic; the count says no copy ran.
    assert_eq!(podman.calls().len(), 7);
    let state = projects::recorded_pod_state(&pool, &project.id, &unit_paths.reference_dir)
        .await
        .unwrap()
        .expect("the pod was deposited");
    assert!(!state.carries_schema_dump, "no dump in this tree");
}

#[sqlx::test]
async fn the_gesture_after_a_failed_copy_copies_again(pool: SqlitePool) {
    // The failed gesture left the project in the Container mode, so its
    // mode no longer says a copy is due: the backup it could not consume
    // does, and this is the retry ADR 0025 promises the developer.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "retried", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .set_mode(&project.id, DevMode::Container)
        .await
        .unwrap();
    // What the failed copy left behind, for this member and this way.
    std::fs::create_dir_all(&unit_paths.data_backup_dir).unwrap();
    let volume_key = projects::volume_key(&project.id).unwrap();
    std::fs::write(
        unit_paths.data_backup_dir.join(format!(
            "fadogen-retried-{volume_key}-mariadb12-data.to-container.sql.gz"
        )),
        b"gzip",
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart the pod service
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\n".into(),
            stderr: String::new(),
        }) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(&project.id, "retried", &["mariadb12"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(ok_ssh()) // the native instance holds the database
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "H4sIAAAAAAAAA+3BMQ==\n".into(),
            stderr: String::new(),
        }) // the member is saved again
        .ssh_output(ok_ssh()); // the native data is loaded into it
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
    .expect("the retry succeeds");

    assert_eq!(podman.calls().len(), 12);
    assert!(
        std::fs::read_dir(&unit_paths.data_backup_dir)
            .is_ok_and(|mut entries| entries.next().is_none()),
        "the landed copy consumed the backup"
    );
}

#[sqlx::test]
async fn a_copy_that_fails_keeps_the_project_in_the_container_mode_and_surfaces(pool: SqlitePool) {
    // Every refusal is behind the mode write by the time a member
    // exists to copy into (review of PR #63): the failed copy reloads
    // the member from its backup and surfaces, the project stays where
    // the gesture put it, and the proxy still follows what the
    // reference copies say.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "broken", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart the pod service
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\n".into(),
            stderr: String::new(),
        }) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(&project.id, "broken", &["mariadb12"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(ok_ssh()) // the native instance holds the database
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "H4sIAAAAAAAAA+3BMQ==\n".into(),
            stderr: String::new(),
        }) // the member is saved
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(21),
            stdout: String::new(),
            stderr: String::new(),
        }) // the load fails
        .ssh_output(ok_ssh()); // the member goes back to its backup
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        podman: Some(&podman),
        ..Default::default()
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
    .expect_err("the copy's failure surfaces");
    assert!(failure.to_string().contains("copied"), "{failure}");

    assert_eq!(podman.calls().len(), 13);
    assert_eq!(
        project_mode(&pool, &project.id).await.unwrap(),
        DevMode::Container
    );
    // Save, empty, reload, THEN render: the proxy follows a gesture
    // whose copy is settled, failure included (ADR 0025).
    assert_eq!(steps.steps.last(), Some(&PStep::ApplyProxy));
    assert_eq!(steps.calls_before_the_proxy, Some(13));
}
