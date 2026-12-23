use super::*;

#[sqlx::test]
async fn a_copy_whose_volume_cannot_be_witnessed_is_refused_and_stays_owed(pool: SqlitePool) {
    // Witnessed after the copy, a witness that could not be written
    // would leave a landed copy with its token consumed and nothing that
    // ever retries it. Witnessed before, it refuses the copy: the token
    // stands, and the next gesture tries both again.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "unwitnessed", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    let entry = entry_up_to_the_restart()
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(125),
            stdout: String::new(),
            stderr: "Error: database is locked".into(),
        }); // the volume cannot be inspected
    gesture(
        &entry,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect_err("the missing witness surfaces");

    assert_eq!(
        scripts_run_in(&entry, "'fadogen-unwitnessed-db'").len(),
        1,
        "the identity SQL alone, no copy phase"
    );
    assert!(copy_due_of(&unit_paths, "unwitnessed", &project.id).database);
}

#[sqlx::test]
async fn a_volume_recreated_since_its_copy_never_comes_back_over_the_native_data(pool: SqlitePool) {
    // The Machine was removed and created again: the pod runs on fresh
    // empty volumes. The return reads the witness of the copy, finds
    // another volume, and leaves the native instance alone, the only
    // truth left of the project's data (issue #360).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "recreated", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    let entry = entry_up_to_the_restart()
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(&project.id, "recreated", &["mariadb12"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(ok_ssh()) // the native instance holds the database
        .ssh_output(saved()) // the member is saved
        .ssh_output(ok_ssh()); // the native data is loaded into it
    gesture(
        &entry,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect("the entry copies");
    assert_eq!(
        copy_due_of(&unit_paths, "recreated", &project.id),
        copy_due::CopyDue::default()
    );

    // Only the read of the volume is scripted: a copy phase would panic
    // on its first call.
    let volume_key = projects::volume_key(&project.id).unwrap();
    let recreated = ScriptedPodman::new().ssh_output(crate::infra::podman::CommandOutput {
        code: Some(0),
        stdout: format!(
            "fadogen-recreated-{volume_key}-mariadb12-data 2026-11-15 18:40:52 +0000 UTC\n"
        ),
        stderr: String::new(),
    });
    let (emitter, _events) = recording_emitter();
    data_copy::copy_back_to_native(
        &recreated,
        &pool,
        &unit_paths,
        &project.id,
        &emitter,
        Platform::MACOS_ARM64,
    )
    .await
    .expect("the return goes through without a copy");

    assert_eq!(recreated.calls().len(), 1);
    assert!(copy_due_of(&unit_paths, "recreated", &project.id).database);
}

#[sqlx::test]
async fn a_member_never_filled_comes_back_to_native_without_a_copy(pool: SqlitePool) {
    // The native instance is still the only truth of a member whose
    // token stands: copying that empty member back would destroy it.
    // No copy phase runs for it, and the return consumes the token.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "hollow", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    enter_and_fail_the_reconciliation(&pool, &unit_paths, &project.id).await;

    let inputs = projects::native_plan_inputs(&pool, &unit_paths.reference_dir, &project.id)
        .await
        .unwrap();
    assert!(inputs.copy_due.database, "the plan is told the copy is due");

    // Nothing scripted: a copy phase would panic on its first call.
    let untouched = ScriptedPodman::new();
    let (emitter, _events) = recording_emitter();
    data_copy::copy_back_to_native(
        &untouched,
        &pool,
        &unit_paths,
        &project.id,
        &emitter,
        Platform::MACOS_ARM64,
    )
    .await
    .expect("the return goes through without a copy");
    assert!(untouched.calls().is_empty());

    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // batched deposit without [Install]
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // stop the pod service
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(3),
            stdout: "inactive\n".into(),
            stderr: String::new(),
        }); // is-active for the identity reconciliation
    gesture(
        &podman,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Native,
    )
    .await
    .expect("the return succeeds");

    assert_eq!(
        project_mode(&pool, &project.id).await.unwrap(),
        DevMode::Native
    );
    assert_eq!(
        copy_due_of(&unit_paths, "hollow", &project.id),
        copy_due::CopyDue::default(),
        "the return consumed the token"
    );
}
