use super::*;

#[sqlx::test]
async fn switch_project_off_falls_back_when_the_spec_cannot_resolve(pool: SqlitePool) {
    // The tree is not the only way a spec refuses to resolve: an
    // unreadable .env (or a PHP version without image) must not pin a
    // running pod on either, off falls back to the deposited identity
    // on ANY resolution failure (review of PR #63).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let envless = create_project(&pool, "envbroken-off", "8.4").await;
    claim_port(&pool, &envless.id, 20777).await;
    // A directory under the .env name: readable as a path, not a file.
    let env = std::path::Path::new(&envless.path).join(".env");
    let _ = std::fs::remove_file(&env);
    std::fs::create_dir_all(&env).unwrap();
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-envbroken-off.pod"),
        "[Pod]\nPodName=fadogen-envbroken-off\n\n[Install]\nWantedBy=default.target\n",
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // redeposit fadogen-envbroken-off.pod (stripped)
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // stop fadogen-envbroken-off-pod.service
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
        &envless.id,
        ProjectTarget::Container(false),
        &mut steps,
    )
    .await
    .expect("the degraded off succeeds");

    assert_eq!(
        podman.calls().last(),
        Some(&PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "stop",
            "fadogen-envbroken-off-pod.service",
        ]))
    );
    let reference =
        std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-envbroken-off.pod"))
            .unwrap();
    assert!(!reference.contains("[Install]"));
}

#[sqlx::test]
async fn a_degraded_off_without_a_copy_blind_removes_the_identity(pool: SqlitePool) {
    // No reference copy is NOT proof that nothing was deposited: a
    // first ON deposit can have landed remote Quadlets and lost the
    // Machine before any copy. The degraded OFF runs the
    // identity-derived blind removal, tolerant stop, rm of every
    // catalog shape, daemon-reload, so the remote ON pod cannot keep
    // running or return at Machine boot (review of PR #63). Only the
    // proxy is re-reconciled afterwards.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let ghost = create_project(&pool, "ghosted-noop", "8.4").await;
    std::fs::remove_dir_all(&ghost.path).unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(5),
            ..Default::default()
        }) // stop of the pod service: not loaded, tolerated
        .ssh_output(ok_ssh()) // rm -f of every catalog shape
        .ssh_output(ok_ssh()); // daemon-reload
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
        &ghost.id,
        ProjectTarget::Container(false),
        &mut steps,
    )
    .await
    .expect("the degraded off succeeds");

    let calls = podman.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        calls[0],
        PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "stop",
            "fadogen-ghosted-noop-pod.service",
        ])
    );
    assert!(matches!(&calls[1], PodmanCall::Ssh { command, .. } if command[0] == "rm"));
    assert_eq!(
        calls[2],
        PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
    );
    assert_eq!(steps.steps, vec![PStep::EnsureRuntime, PStep::ApplyProxy]);
}

#[sqlx::test]
async fn a_degraded_off_repins_on_and_never_stops_when_the_redeposit_fails(pool: SqlitePool) {
    // The degraded OFF's redeposit failed: whether the remote kept the
    // ON rendering or took OFF without the copy advancing, stopping
    // would leave the recorded ON state routing the proxy to a stopped
    // pod, and a later startup would redeposit ON without a start. The
    // remote file is re-pinned to the surviving ON copy and nothing is
    // stopped: state stays ON everywhere, the failure surfaces (review
    // of PR #63).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let ghost = create_project(&pool, "ghosted-fail", "8.4").await;
    claim_port(&pool, &ghost.id, 20777).await;
    std::fs::remove_dir_all(&ghost.path).unwrap();
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    let deposited = "[Pod]\nPodName=fadogen-ghosted-fail\n\n[Install]\nWantedBy=default.target\n";
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-ghosted-fail.pod"),
        deposited,
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(1),
            stderr: "disk full".into(),
            ..Default::default()
        }) // redeposit of the stripped OFF rendering fails
        .ssh_output(ok_ssh()) // re-pin: redeposit the surviving ON copy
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
        &ghost.id,
        ProjectTarget::Container(false),
        &mut steps,
    )
    .await
    .expect_err("the failed redeposit surfaces");

    assert!(matches!(err, ServiceError::UnitFailed { .. }));
    let calls = podman.calls();
    assert_eq!(calls.len(), 3);
    assert!(calls.iter().all(|call| {
        !matches!(call, PodmanCall::Ssh { command, .. }
            if command.contains(&"stop".to_string()))
    }));
    assert_eq!(
        calls[1],
        raw_deposit_call("fadogen-ghosted-fail.pod", deposited)
    );
    // The copy did not advance: the desired state is still on.
    let reference =
        std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-ghosted-fail.pod")).unwrap();
    assert_eq!(reference, deposited);
}

#[sqlx::test]
async fn switch_project_on_still_refuses_a_missing_tree(pool: SqlitePool) {
    // On needs the tree: the .env derivation and the write probe both
    // read it, and a pod bind-mounting a dead path would recreate the
    // directory through the mount.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let treeless = create_project(&pool, "treeless-on", "8.4").await;
    std::fs::remove_dir_all(&treeless.path).unwrap();
    let podman = ScriptedPodman::new();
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
        &treeless.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect_err("a missing tree refuses switching on");

    assert!(matches!(err, ServiceError::InvalidInput(_)));
    assert!(podman.calls().is_empty());
    // The Engine and the Machine were made ready first; the resolution
    // then refused this project alone, before any mutation.
    assert_eq!(steps.steps, vec![PStep::EnsureRuntime]);
}

#[sqlx::test]
async fn the_machine_is_made_ready_by_the_first_project_that_needs_it(pool: SqlitePool) {
    // The Engine and the Machine are assured on demand, by the gesture
    // that moves a project INTO the Container mode, never by the one
    // that takes it out, which must not create nor boot a VM to switch
    // a project away from it (ADR 0025).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    let repo = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone());
    repo.set_mode(&alpha.id, DevMode::Native)
        .await
        .expect("the project starts native");
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // restart the pod service
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps::default();
    let handles = ModeHandles {
        podman: &podman,
        unit_paths: &unit_paths,
        pool: &pool,
        emitter: &emitter,
        mode_switch_lock: &lock,
        platform: Platform::MACOS_ARM64,
    };

    switch_project(
        &handles,
        &alpha.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect("the gesture succeeds");

    assert_eq!(steps.steps.first(), Some(&PStep::EnsureRuntime));
    assert_eq!(
        repo.get_by_id(&alpha.id).await.unwrap().mode,
        DevMode::Container,
        "the mode is persisted on the row, past every refusal"
    );

    // The way back: no runtime is ensured, the pod is switched off and
    // the project renders to the PHP-FPM of its version.
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // batched deposit without [Install]
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // stop the pod service
    let handles = ModeHandles {
        podman: &podman,
        unit_paths: &unit_paths,
        pool: &pool,
        emitter: &emitter,
        mode_switch_lock: &lock,
        platform: Platform::MACOS_ARM64,
    };
    let mut steps = RecordingProjectSteps::default();
    switch_project(&handles, &alpha.id, ProjectTarget::Native, &mut steps)
        .await
        .expect("the gesture succeeds");

    assert!(
        !steps.steps.contains(&PStep::EnsureRuntime),
        "going native must never create nor boot a Machine: {:?}",
        steps.steps
    );
    assert_eq!(
        repo.get_by_id(&alpha.id).await.unwrap().mode,
        DevMode::Native
    );
}
