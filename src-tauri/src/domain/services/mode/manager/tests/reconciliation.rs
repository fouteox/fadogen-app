use super::*;

#[sqlx::test]
async fn the_gesture_after_an_entry_that_failed_before_any_backup_copies(pool: SqlitePool) {
    // The mode is written before the deposit, so an entry that fails
    // between that write and the first backup leaves a container
    // project no backup says anything about: the token written before
    // the mode is what makes the next gesture copy (issue #205).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "owed", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    enter_and_fail_the_reconciliation(&pool, &unit_paths, &project.id).await;
    assert!(copy_due_of(&unit_paths, "owed", &project.id).database);
    // What the project's page reads, a relaunch of the app included:
    // the token is a file, nothing in memory.
    let state = projects::recorded_pod_state(&pool, &project.id, &unit_paths.reference_dir)
        .await
        .unwrap()
        .expect("the pod was deposited");
    assert_eq!(
        state.copy_due,
        copy_due::CopyDue {
            database: true,
            cache: false
        }
    );

    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart the pod service
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(&project.id, "owed", &["mariadb12"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(ok_ssh()) // the native instance holds the database
        .ssh_output(saved()) // the member is saved
        .ssh_output(ok_ssh()); // the native data is loaded into it
    gesture(
        &podman,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect("the second gesture succeeds");

    let scripts = scripts_run_in(&podman, "'fadogen-owed-db'");
    assert_eq!(scripts.len(), 4, "identity, probe, save, load: {scripts:?}");
    assert!(scripts[2].contains("mariadb-dump"));
    assert!(scripts[3].contains("DROP DATABASE IF EXISTS `owed`"));
    assert_eq!(
        copy_due_of(&unit_paths, "owed", &project.id),
        copy_due::CopyDue::default(),
        "the landed copy consumed the token"
    );
}

#[sqlx::test]
async fn an_entry_whose_native_instance_lacks_the_database_owes_nothing(pool: SqlitePool) {
    // A project cloned on a machine where another one installed the engine:
    // the instance on its port never held its database. The project enters
    // its pod, and no later gesture has a copy to replay (issue #761).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_postgresql(&pool, "cloned", "17", 5432).await;
    claim_port(&pool, &project.id, 20777).await;
    let podman = entry_up_to_the_restart()
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(&project.id, "cloned", &["postgresql17"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(crate::domain::services::mode::data_copy::SOURCE_ABSENT),
            stdout: String::new(),
            stderr: String::new(),
        }); // the native instance does not hold the database

    gesture(
        &podman,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect("the project enters its pod");

    let scripts = scripts_run_in(&podman, "'fadogen-cloned-db'");
    assert_eq!(scripts.len(), 2, "identity, probe: {scripts:?}");
    assert_eq!(
        copy_due_of(&unit_paths, "cloned", &project.id),
        copy_due::CopyDue::default(),
        "nothing is owed to the member"
    );
}

#[sqlx::test]
async fn an_entry_refused_over_a_superuser_extension_copies_once_it_is_dropped(pool: SqlitePool) {
    // The native database carries an extension the load could not
    // create: the copy is refused before any backup, and the token
    // stays, so the gesture that follows the extension's removal copies
    // without anything else to do (issue #309).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_postgresql(&pool, "extended", "17", 5432).await;
    claim_port(&pool, &project.id, 20777).await;

    let refused = entry_up_to_the_restart()
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(&project.id, "extended", &["postgresql17"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "pg_stat_statements\n".into(),
            stderr: String::new(),
        }); // the probe of the source
    let failure = gesture(
        &refused,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect_err("the copy is refused");
    let ServiceError::UntrustedPostgresExtensions { name, extensions } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(name, "extended");
    assert_eq!(extensions, &["pg_stat_statements"]);
    let scripts = scripts_run_in(&refused, "'fadogen-extended-db'");
    assert_eq!(scripts.len(), 2, "identity, probe: {scripts:?}");
    assert!(
        !unit_paths.data_backup_dir.exists(),
        "the refusal took no backup"
    );
    assert!(copy_due_of(&unit_paths, "extended", &project.id).database);

    let dropped = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists postgres
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // start the pod service
        .ssh_output(volumes_created(&project.id, "extended", &["postgresql17"])) // the witnessed volumes are the same
        .ssh_output(volumes_created(&project.id, "extended", &["postgresql17"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(ok_ssh()) // the probe finds nothing left
        .ssh_output(saved()) // the member is saved
        .ssh_output(ok_ssh()); // the native data is loaded into it
    gesture(
        &dropped,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect("the gesture after the removal copies");
    let scripts = scripts_run_in(&dropped, "'fadogen-extended-db'");
    assert_eq!(scripts.len(), 3, "probe, save, load: {scripts:?}");
    assert!(scripts[1].contains("pg_dump"));
    assert_eq!(
        copy_due_of(&unit_paths, "extended", &project.id),
        copy_due::CopyDue::default(),
        "the landed copy consumed the token"
    );
}

#[sqlx::test]
async fn a_project_switched_off_keeps_what_it_is_owed_until_it_is_switched_on(pool: SqlitePool) {
    // A stopped pod has no member to copy into: the gesture that
    // switches it off runs no copy, and the token outlives it.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "paused", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    enter_and_fail_the_reconciliation(&pool, &unit_paths, &project.id).await;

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
        ProjectTarget::Container(false),
    )
    .await
    .expect("the project is switched off");

    assert!(scripts_run_in(&podman, "'fadogen-paused-db'").is_empty());
    assert!(copy_due_of(&unit_paths, "paused", &project.id).database);
}

#[sqlx::test]
async fn a_copy_owed_to_a_database_member_waits_for_it_when_the_receipt_is_current(
    pool: SqlitePool,
) {
    // The receipt of the first gesture is current, so the second one
    // skips the reconciliation and nobody has read the member when its
    // copy starts: the copy is what waits for it (issue #204).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "replayed", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;

    let first = entry_up_to_the_restart()
        .ssh_output(active()) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(&project.id, "replayed", &["mariadb12"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(1),
            stdout: String::new(),
            stderr: String::new(),
        }); // the member cannot be saved
    gesture(
        &first,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect_err("the copy's failure surfaces");
    assert!(copy_due_of(&unit_paths, "replayed", &project.id).database);

    let second = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // start the pod service
        .ssh_output(volumes_created(&project.id, "replayed", &["mariadb12"])) // the witnessed volumes are the same
        .ssh_output(volumes_created(&project.id, "replayed", &["mariadb12"])) // the volume the copy will land in is witnessed
        .ssh_output(member_is("activating"))
        .ssh_output(active()) // the member settled
        .ssh_output(ok_ssh()) // the native instance holds the database
        .ssh_output(saved()) // the member is saved
        .ssh_output(ok_ssh()); // the native data is loaded into it
    gesture(
        &second,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect("the copy waits, then passes");

    let scripts = scripts_run_in(&second, "'fadogen-replayed-db'");
    assert_eq!(
        scripts.len(),
        3,
        "probe, save, load, no identity SQL: {scripts:?}"
    );
    assert_eq!(
        copy_due_of(&unit_paths, "replayed", &project.id),
        copy_due::CopyDue::default()
    );
}
