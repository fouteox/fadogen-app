use super::*;

#[sqlx::test]
async fn switch_project_off_repins_the_surviving_copy_and_never_stops_on_a_failed_deposit(
    pool: SqlitePool,
) {
    // The pod file's OFF rendering did not verifiably land: the
    // surviving copy still says ON. Stopping anyway would leave the
    // proxy routing to a stopped pod while the recorded state, read by
    // the UI and by the next switch, says ON (review of PR #63): the
    // gesture stops nothing, re-pins the remote file to the surviving
    // ON copy so every side stays consistent, and the failure surfaces
    // for the user to retry.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    let deposited = format!(
        "# FadogenProject={}\n[Pod]\nPodName=fadogen-alpha\n\n[Install]\nWantedBy=default.target\n",
        projects::volume_key(&alpha.id).unwrap()
    );
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-alpha.pod"),
        &deposited,
    )
    .unwrap();
    // The member's copy survives from the same earlier deposit: the
    // repair re-pins it alongside the pod instead of removing it.
    let member_copy = "[Container]\nImage=docker.io/serversideup/php:8.4.20-frankenphp\n";
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-alpha-php.container"),
        member_copy,
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(1),
            stderr: "disk full".into(),
            ..Default::default()
        }) // the batched deposit fails: nothing of the batch landed
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // re-pin: redeposit the surviving ON pod copy
        .ssh_output(ok_ssh()) // re-pin: daemon-reload
        .ssh_output(ok_ssh()) // re-pin: redeposit the surviving member copy
        .ssh_output(ok_ssh()); // re-pin: daemon-reload
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps::default();

    let err = switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        },
        &alpha.id,
        ProjectTarget::Container(false),
        &mut steps,
    )
    .await
    .expect_err("the failed deposit surfaces");

    assert!(matches!(
        err,
        ServiceError::UnitFailed { name, .. } if name.contains("fadogen-alpha.pod")
    ));
    let calls = podman.calls();
    assert_eq!(calls.len(), 6);
    // No stop was ever issued, and the re-pin carried the surviving ON
    // rendering back to the Machine.
    assert!(calls.iter().all(|call| {
        !matches!(call, PodmanCall::Ssh { command, .. }
            if command.contains(&"stop".to_string()))
    }));
    assert_eq!(calls[2], raw_deposit_call("fadogen-alpha.pod", &deposited));
    // The partial deposit still mutated the Machine: the startup
    // snapshot is superseded all the same.
    assert_eq!(
        steps.steps,
        vec![PStep::EnsureRuntime, PStep::StopTunnel, PStep::ApplyProxy]
    );
    // The copy did not advance: the desired state is still on, and the
    // marker stays pending for the next gesture to retry.
    let reference =
        std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha.pod")).unwrap();
    assert_eq!(reference, deposited);
    assert!(
        !unit_paths
            .reference_dir
            .join("fadogen-alpha.applied")
            .exists()
    );
}

#[sqlx::test]
async fn switch_project_off_still_stops_when_only_a_member_copy_fails(pool: SqlitePool) {
    // The `.pod` OFF rendering IS recorded, only a member's host copy
    // failed. Suppressing the stop would leave the pod running with OFF
    // recorded, and the next startup's try-restart would keep it alive
    // and mark it applied: the failed member is repaired first, then
    // the stop still runs (review of PR #63).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "offmember", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-offmember.pod"),
        format!(
            "# FadogenProject={}\n[Pod]\nPodName=fadogen-offmember\n\n[Install]\nWantedBy=default.target\n",
            projects::volume_key(&alpha.id).unwrap()
        ),
    )
    .unwrap();
    // The member's copy write fails; no earlier copy exists.
    std::fs::create_dir(
        unit_paths
            .reference_dir
            .join("fadogen-offmember-php.container.tmp"),
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // deposit fadogen-offmember.pod (OFF, recorded)
        .ssh_output(ok_ssh()) // deposit fadogen-offmember-php.container (copy fails)
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // repair: stop the unrecorded member
        .ssh_output(ok_ssh()) // repair: rm its remote file
        .ssh_output(ok_ssh()) // repair: daemon-reload
        .ssh_output(ok_ssh()); // stop fadogen-offmember-pod.service, still runs
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps::default();

    let err = switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        },
        &alpha.id,
        ProjectTarget::Container(false),
        &mut steps,
    )
    .await
    .expect_err("the failed member copy surfaces");

    assert!(matches!(err, ServiceError::UnitFailed { .. }));
    assert_eq!(
        podman.calls().last(),
        Some(&PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "stop",
            "fadogen-offmember-pod.service",
        ]))
    );
    // The recorded state is OFF, as deposited.
    assert!(
        !projects::project_is_switched_on(
            &unit_paths.reference_dir,
            "offmember",
            &projects::volume_key(&alpha.id).unwrap(),
        )
        .unwrap()
    );
}

#[sqlx::test]
async fn switch_project_on_skips_the_start_when_stale_removal_fails(pool: SqlitePool) {
    // The .env moved its database to another engine and removing the
    // stale member failed: starting the pod would bring the old member
    // back up alongside the new one on the same port (review of
    // PR #63). The deposit still lands, no service gesture runs, the
    // stale marker is cleared so the next launch retries, and the
    // failure surfaces.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "stalefail", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    // A stale member deposited by a past .env, its identity-bearing
    // pod copy landed with it, or the family would read as an
    // identity-less residue and be swept instead (review of PR #63).
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-stalefail.pod"),
        format!(
            "# FadogenProject={}\n[Pod]\nPodName=fadogen-stalefail\n",
            projects::volume_key(&alpha.id).unwrap()
        ),
    )
    .unwrap();
    std::fs::write(
        unit_paths
            .reference_dir
            .join("fadogen-stalefail-db.container"),
        "[Container]\n",
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(1),
            stderr: "job canceled".into(),
            ..Default::default()
        }); // stop of the stale member fails: removal aborts, NO deposit, NO start
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps::default();

    let err = switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        },
        &alpha.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect_err("the failed stale removal surfaces");

    assert!(matches!(err, ServiceError::UnitFailed { .. }));
    // The ON deposit never runs while the stale member survives: an
    // enabled pod definition beside it would be started by a Machine
    // reboot, replacement and survivor on the same port (review of
    // PR #63). The prior recorded rendering stays untouched.
    let calls = podman.calls();
    assert_eq!(calls.len(), 2);
    assert!(calls.iter().all(|call| {
        !matches!(call, PodmanCall::Ssh { command, .. }
            if command.contains(&"start".to_string()) || command.contains(&"restart".to_string()))
    }));
    let copy =
        std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-stalefail.pod")).unwrap();
    assert!(copy.contains("PodName=fadogen-stalefail"));
    assert!(!copy.contains("[Install]"));
    assert!(
        !unit_paths
            .reference_dir
            .join("fadogen-stalefail.applied")
            .exists()
    );
}
