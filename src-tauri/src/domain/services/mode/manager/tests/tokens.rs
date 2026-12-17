use super::*;

#[sqlx::test]
async fn an_entry_whose_token_cannot_be_written_is_refused_and_mutates_nothing(pool: SqlitePool) {
    // The last refusal before the mode write: a mode written with no
    // token is the very defect of issue #205.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "refused", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    // A file where the tokens' directory goes: nothing can be written
    // under it.
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    std::fs::write(unit_paths.reference_dir.join(".copy-due"), "#").unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()); // image exists mariadb

    let failure = gesture(
        &podman,
        &pool,
        &unit_paths,
        &project.id,
        ProjectTarget::Container(true),
    )
    .await
    .expect_err("the gesture is refused");

    assert!(failure.to_string().contains("copy-due token"), "{failure}");
    assert_eq!(
        project_mode(&pool, &project.id).await.unwrap(),
        DevMode::Native
    );
    assert_eq!(podman.calls().len(), 2, "nothing was deposited");
    assert!(
        !unit_paths
            .reference_dir
            .join("fadogen-refused.pod")
            .exists()
    );
}

#[sqlx::test]
async fn a_purge_that_fails_leaves_no_copy_due_token_behind(pool: SqlitePool) {
    // The purge refuses before the tokens: a token left by a refused
    // entry is harmless, but the order says nothing moved at all.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_with_a_native_mariadb(&pool, "unpurged", "12", 3306).await;
    claim_port(&pool, &project.id, 20777).await;
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()); // image exists mariadb
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        purge_failure: Some(purge_refused()),
        ..RecordingProjectSteps::default()
    };

    let failure = switch_project(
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
    .expect_err("the gesture is refused");

    assert!(
        matches!(failure, ServiceError::PathCachesNotPurged { .. }),
        "{failure:?}"
    );
    assert_eq!(
        copy_due_of(&unit_paths, "unpurged", &project.id),
        copy_due::CopyDue::default()
    );
}

#[sqlx::test]
async fn the_orphan_sweep_removes_the_tokens_of_a_deleted_project(pool: SqlitePool) {
    let (_unit_dir, unit_paths) = test_unit_paths();
    let living = project_with_a_native_mariadb(&pool, "living", "12", 3306).await;
    let living_key = projects::volume_key(&living.id).unwrap();
    for volume in [
        format!("fadogen-living-{living_key}-mariadb12-data"),
        "fadogen-deleted-e5f6a7b8-mariadb12-data".to_string(),
    ] {
        copy_due::mark(
            &unit_paths.reference_dir,
            &volume,
            copy_due::CopyMember::Database,
        )
        .unwrap();
    }

    // Nothing scripted: no Unit is removed, the tokens alone go.
    let removed = projects::remove_orphan_project_units(
        &ScriptedPodman::new(),
        &pool,
        &unit_paths.reference_dir,
    )
    .await
    .unwrap();

    assert!(removed);
    assert!(copy_due_of(&unit_paths, "living", &living.id).database);
    assert_eq!(
        copy_due::of_project(&unit_paths.reference_dir, "deleted", "e5f6a7b8").unwrap(),
        copy_due::CopyDue::default()
    );
}
