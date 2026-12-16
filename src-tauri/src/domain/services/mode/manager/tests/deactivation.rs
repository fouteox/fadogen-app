use super::*;

#[sqlx::test]
async fn switch_project_off_redeposits_without_install_reloads_then_stops(pool: SqlitePool) {
    // Switching off: redeposit WITHOUT the [Install] section,
    // daemon-reload, stop. The generator drops its wants link at the
    // reload, so the Machine's next boot leaves the pod down.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-alpha.pod"),
        format!(
            "# FadogenProject={}\n[Pod]\nPodName=fadogen-alpha\n\n[Install]\nWantedBy=default.target\n",
            projects::volume_key(&alpha.id).unwrap()
        ),
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // batched deposit of the pod and its member
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // stop fadogen-alpha-pod.service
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
        ProjectTarget::Container(false),
        &mut steps,
    )
    .await
    .expect("the gesture succeeds");

    let calls = podman.calls();
    assert_eq!(calls.len(), 3);
    // Switching off runs nothing: no image check, no write probe.
    assert_eq!(
        steps.steps,
        vec![PStep::EnsureRuntime, PStep::StopTunnel, PStep::ApplyProxy]
    );
    assert_eq!(
        calls[1],
        PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
    );
    assert_eq!(
        calls[2],
        PodmanCall::ssh(&["systemctl", "--user", "stop", "fadogen-alpha-pod.service"])
    );
    let reference =
        std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha.pod")).unwrap();
    assert!(!reference.contains("[Install]"));
    assert!(
        !projects::project_is_switched_on(
            &unit_paths.reference_dir,
            "alpha",
            &projects::volume_key(&alpha.id).unwrap(),
        )
        .unwrap()
    );
    // A stopped pod always starts from the deposited files: applied.
    assert!(
        unit_paths
            .reference_dir
            .join("fadogen-alpha.applied")
            .is_file()
    );
}

#[sqlx::test]
async fn switch_project_off_works_from_the_deposited_copy_when_the_tree_is_gone(pool: SqlitePool) {
    // A switched-on project whose directory was removed cannot be
    // resolved (.env, probe), but leaving it impossible to switch off
    // would keep its pod running and coming back at every Machine boot
    // until the project is deleted (review of PR #63). Off operates
    // from the deposited identity alone: the reference copy is
    // redeposited with its [Install] section stripped, reloaded, and
    // the pod stopped.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let ghosted = create_project(&pool, "ghosted", "8.4").await;
    claim_port(&pool, &ghosted.id, 20777).await;
    std::fs::remove_dir_all(&ghosted.path).unwrap();
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-ghosted.pod"),
        "[Pod]\nPodName=fadogen-ghosted\nPublishPort=127.0.0.1:20777:8080\n\n[Install]\nWantedBy=default.target\n",
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // redeposit fadogen-ghosted.pod (stripped)
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // stop fadogen-ghosted-pod.service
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
        &ghosted.id,
        ProjectTarget::Container(false),
        &mut steps,
    )
    .await
    .expect("the degraded off succeeds");

    let calls = podman.calls();
    assert_eq!(calls.len(), 3);
    // The stripped rendering travels on stdin: the deposited identity,
    // its [Install] section gone.
    let expected = "[Pod]\nPodName=fadogen-ghosted\nPublishPort=127.0.0.1:20777:8080\n";
    assert_eq!(calls[0], raw_deposit_call("fadogen-ghosted.pod", expected));
    assert_eq!(
        calls[1],
        PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
    );
    assert_eq!(
        calls[2],
        PodmanCall::ssh(&["systemctl", "--user", "stop", "fadogen-ghosted-pod.service"])
    );
    assert_eq!(steps.steps, vec![PStep::EnsureRuntime, PStep::ApplyProxy]);
    let reference =
        std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-ghosted.pod")).unwrap();
    assert_eq!(reference, expected);
    assert!(
        !projects::project_is_switched_on(
            &unit_paths.reference_dir,
            "ghosted",
            &projects::volume_key(&ghosted.id).unwrap(),
        )
        .unwrap()
    );
}

#[sqlx::test]
async fn switch_project_removes_the_stale_member_units_before_the_redeposit(pool: SqlitePool) {
    // The .env dropped its database between gestures: the deposited
    // member files must be stopped and removed before the pod starts
    // again, exactly like the mode switch and the startup rollout do,
    // or the dropped database would come back with the pod (review of
    // PR #63).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "stalemember", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    let key = projects::volume_key(&alpha.id).expect("usable project id");
    let volume_file = format!("fadogen-stalemember-{key}-mariadb11-data.volume");
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    // A stale member implies an earlier successful deposit, which
    // always landed the identity-bearing pod copy too: without it the
    // family reads as an identity-less residue and is swept instead
    // (review of PR #63).
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-stalemember.pod"),
        format!("# FadogenProject={key}\n[Pod]\nPodName=fadogen-stalemember\n"),
    )
    .unwrap();
    std::fs::write(unit_paths.reference_dir.join(&volume_file), "[Volume]\n").unwrap();
    std::fs::write(
        unit_paths
            .reference_dir
            .join("fadogen-stalemember-db.container"),
        "[Container]\n",
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // stop the stale members
        .ssh_output(ok_ssh()) // rm their deposited files
        .ssh_output(ok_ssh()) // daemon-reload after the removal
        .ssh_output(ok_ssh()) // batched deposit of the pod and its member
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // restart fadogen-stalemember-pod.service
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
    .expect("the gesture succeeds");

    let calls = podman.calls();
    assert_eq!(calls.len(), 7);
    assert_eq!(
        calls[1],
        PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "stop",
            "fadogen-stalemember-db.service",
            &format!("fadogen-stalemember-{key}-mariadb11-data-volume.service"),
        ])
    );
    assert_eq!(
        calls[2],
        PodmanCall::ssh(&[
            "rm",
            "-f",
            &format!("{}/'{volume_file}'", units::QUADLET_DIR),
            &format!("{}/'fadogen-stalemember-db.container'", units::QUADLET_DIR),
        ])
    );
    // The stale reference copies are gone and nothing redeposited them.
    assert!(!unit_paths.reference_dir.join(&volume_file).exists());
    assert!(
        !unit_paths
            .reference_dir
            .join("fadogen-stalemember-db.container")
            .exists()
    );
}
