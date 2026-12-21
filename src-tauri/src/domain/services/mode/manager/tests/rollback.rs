use super::*;

#[sqlx::test]
async fn a_failed_stop_reverts_the_desired_state_to_on(pool: SqlitePool) {
    // The OFF rendering landed but the running pod refused to stop:
    // leaving OFF recorded, a relaunch would read the still-active pod
    // as a manually started stale disabled one, recycle it onto the OFF
    // rendering and mark it applied, running forever against the
    // recorded state (review of PR #63). The desired state is reverted
    // to ON instead: the running pod, the copy and the UI agree again,
    // and the surfaced failure invites a retry.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "stopfail", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-stopfail.pod"),
        format!(
            "# FadogenProject={}\n[Pod]\nPodName=fadogen-stopfail\n\n[Install]\nWantedBy=default.target\n",
            projects::volume_key(&alpha.id).unwrap()
        ),
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // batched deposit of the OFF rendering
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(1),
            stderr: "job canceled".into(),
            ..Default::default()
        }) // stop fadogen-stopfail-pod.service fails
        .ssh_output(ok_ssh()) // revert: redeposit the ON rendering
        .ssh_output(ok_ssh()); // revert: daemon-reload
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
    .expect_err("the failed stop surfaces");

    assert!(matches!(
        err,
        ServiceError::UnitFailed { .. } | ServiceError::MachineUnavailable(_)
    ));
    assert_eq!(podman.calls().len(), 5);
    // The desired state reads ON again: the running pod and the record
    // agree, and a relaunch will not convert the failed stop into a
    // recycled OFF pod.
    assert!(
        projects::project_is_switched_on(
            &unit_paths.reference_dir,
            "stopfail",
            &projects::volume_key(&alpha.id).unwrap(),
        )
        .unwrap()
    );
}

#[sqlx::test]
async fn switch_project_on_removes_a_member_whose_first_copy_never_landed(pool: SqlitePool) {
    // The member's remote file landed while its very first host copy
    // write failed: an untracked runnable `.container` that
    // stale-member removal and the orphan sweep, both host-copy driven
    //, could never see again (review of PR #63). The gesture starts
    // nothing and removes the unrecorded member from the Machine; the
    // next gesture redeposits it whole.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "memberfail", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    // A directory squatting the member copy's temporary name: the
    // remote deposit succeeds, the host copy write fails, and no
    // earlier copy of the member exists.
    std::fs::create_dir(
        unit_paths
            .reference_dir
            .join("fadogen-memberfail-php.container.tmp"),
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // batched deposit (remote OK, member copy fails)
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // repair: stop the unrecorded member
        .ssh_output(ok_ssh()) // repair: rm its remote file
        .ssh_output(ok_ssh()); // repair: daemon-reload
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
    .expect_err("the failed member copy surfaces");

    assert!(matches!(
        err,
        ServiceError::UnitFailed { detail, .. } if detail.contains("reference copy")
    ));
    let calls = podman.calls();
    assert_eq!(calls.len(), 6);
    assert!(calls.iter().all(|call| {
        !matches!(call, PodmanCall::Ssh { command, .. }
            if command.contains(&"start".to_string()) || command.contains(&"restart".to_string()))
    }));
    assert_eq!(
        calls[3],
        PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "stop",
            "fadogen-memberfail-php.service",
        ])
    );
    assert_eq!(
        calls[4],
        PodmanCall::ssh(&[
            "rm",
            "-f",
            &format!("{}/'fadogen-memberfail-php.container'", units::QUADLET_DIR),
        ])
    );
    assert!(
        !unit_paths
            .reference_dir
            .join("fadogen-memberfail.applied")
            .exists()
    );
}

#[sqlx::test]
async fn a_failed_enable_gesture_invalidates_the_stale_marker(pool: SqlitePool) {
    // The pod was OFF with a current marker; enabling it makes that
    // marker stale, and a start that fails would leave it behind, the
    // next launch would then see an enabled inactive pod WITH a marker,
    // skip the retry reserved for marker-less pods, and re-mark it
    // applied while it stays down for good (review of PR #63). A failed
    // enable clears the marker so the launch retry can tell this from a
    // pod stopped by hand.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "markstale", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-markstale.pod"),
        format!(
            "# FadogenProject={}\n[Pod]\nPodName=fadogen-markstale\n",
            projects::volume_key(&alpha.id).unwrap()
        ),
    )
    .unwrap();
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-markstale.applied"),
        "# the OFF configuration, current until this gesture",
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // batched deposit of the pod and its member
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(1),
            stderr: "start request repeated too quickly".into(),
            ..Default::default()
        }); // restart fadogen-markstale-pod.service fails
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
    .expect_err("the failed start surfaces");

    assert!(matches!(err, ServiceError::UnitFailed { .. }));
    // The stale marker is gone: the next launch retries the start
    // instead of re-marking the pod applied while it stays down.
    assert!(
        !unit_paths
            .reference_dir
            .join("fadogen-markstale.applied")
            .exists()
    );
    // The desired state DID advance: the copy records ON.
    assert!(
        projects::project_is_switched_on(
            &unit_paths.reference_dir,
            "markstale",
            &projects::volume_key(&alpha.id).unwrap(),
        )
        .unwrap()
    );
}
