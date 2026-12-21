use super::*;

#[sqlx::test]
async fn switch_project_on_never_starts_a_pod_whose_copy_write_failed(pool: SqlitePool) {
    // Enabling a deposited switched-off pod: the remote write succeeds
    // but the atomic host-copy write fails, so the surviving copy still
    // says OFF while the remote Quadlet says ON. Starting it would make
    // the UI and the Caddy proxy disagree with the running pod, and
    // systemd would bring it back at the next Machine boot against the
    // recorded desired state (review of PR #63). The gesture must not
    // start the pod, and re-pins the remote file to the surviving
    // copy, so the state stays OFF everywhere.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "copyfail", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    let off_copy = format!(
        "# FadogenProject={}\n[Pod]\nPodName=fadogen-copyfail\nPublishPort=127.0.0.1:20777:8080\n",
        projects::volume_key(&alpha.id).unwrap()
    );
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-copyfail.pod"),
        &off_copy,
    )
    .unwrap();
    // A directory squatting the atomic write's temporary name: the
    // remote deposit succeeds, the host copy write of the .pod fails.
    std::fs::create_dir(unit_paths.reference_dir.join("fadogen-copyfail.pod.tmp")).unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // batched deposit (remote OK, host copy fails)
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // re-pin: redeposit the surviving OFF copy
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
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect_err("the failed copy write surfaces");

    assert!(matches!(
        err,
        ServiceError::UnitFailed { detail, .. } if detail.contains("reference copy")
    ));
    let calls = podman.calls();
    assert_eq!(calls.len(), 5);
    // No start or restart was ever issued: the re-pin deposit carries
    // the surviving OFF rendering back to the Machine.
    assert!(calls.iter().all(|call| {
        !matches!(call, PodmanCall::Ssh { command, .. }
            if command.contains(&"start".to_string()) || command.contains(&"restart".to_string()))
    }));
    assert_eq!(
        calls[3],
        raw_deposit_call("fadogen-copyfail.pod", &off_copy)
    );
    // The copy still records OFF and no marker advanced.
    let reference =
        std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-copyfail.pod")).unwrap();
    assert_eq!(reference, off_copy);
    assert!(
        !unit_paths
            .reference_dir
            .join("fadogen-copyfail.applied")
            .exists()
    );
}

#[sqlx::test]
async fn switch_project_on_starts_instead_of_restarting_when_already_applied(pool: SqlitePool) {
    // The applied marker records the exact configuration the pod last
    // ran (or was stopped) with: when it is current, a restart would
    // needlessly recycle a healthy pod, `start`, a no-op on an active
    // service, is the right gesture (same rule as the mode switch).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart (first gesture, no marker)
        .ssh_output(ok_ssh()) // image exists php (second gesture)
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // start (marker current)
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
        &alpha.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect("first gesture succeeds");
    switch_project(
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
    .expect("second gesture succeeds");

    let calls = podman.calls();
    assert_eq!(calls.len(), 8);
    assert_eq!(
        calls[3],
        PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "restart",
            "fadogen-alpha-pod.service"
        ])
    );
    assert_eq!(
        calls[7],
        PodmanCall::ssh(&["systemctl", "--user", "start", "fadogen-alpha-pod.service"])
    );
}

#[sqlx::test]
async fn a_switch_on_recycles_once_a_running_pod_whose_member_went_down(pool: SqlitePool) {
    // Issue #362: a member stopped behind the app while its pod ran.
    // `start` is a no-op on the running pod, so the developer's gesture
    // restarts it once, and succeeds when the pod then serves.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    let down = crate::infra::podman::CommandOutput {
        code: Some(3),
        stdout: "inactive\nactive\n".into(),
        stderr: String::new(),
    };
    let up = crate::infra::podman::CommandOutput {
        code: Some(0),
        stdout: "active\nactive\n".into(),
        stderr: String::new(),
    };
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart (first gesture, no marker)
        .ssh_output(up.clone()) // the pod serves
        .ssh_output(ok_ssh()) // image exists php (second gesture)
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // start (marker current)
        .ssh_output(down) // the PHP member went down
        .ssh_output(ok_ssh()) // restart
        .ssh_output(up); // the pod serves
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        verify_serving_for_real: true,
        ..RecordingProjectSteps::default()
    };
    let handles = ModeHandles {
        podman: &podman,
        unit_paths: &unit_paths,
        pool: &pool,
        emitter: &emitter,
        mode_switch_lock: &lock,
        platform: Platform::MACOS_ARM64,
    };

    for _ in 0..2 {
        switch_project(
            &handles,
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");
    }

    let calls = podman.calls();
    assert_eq!(calls.len(), 12);
    assert_eq!(
        calls[8],
        PodmanCall::ssh(&["systemctl", "--user", "start", "fadogen-alpha-pod.service"])
    );
    assert_eq!(
        calls[10],
        PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "restart",
            "fadogen-alpha-pod.service"
        ])
    );
    assert!(projects::has_applied_marker(&unit_paths.reference_dir, "alpha").unwrap());
}
