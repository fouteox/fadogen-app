use super::*;

#[sqlx::test]
async fn a_native_gesture_whose_stop_fails_leaves_the_project_in_container_mode(pool: SqlitePool) {
    // The mode is the LAST thing the gesture writes. A stop that cannot
    // land leaves the project a container project, reverted to its
    // recorded ON state: the running pod, the copy and the Proxy local
    // agree, and the launch reconciliation still reaches it. A native
    // row with a running pod would be reachable by nothing, no
    // reconciliation resolves a native project (ADR 0025).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "stuck", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-stuck.pod"),
        format!(
            "# FadogenProject={}\n[Pod]\nPodName=fadogen-stuck\n\n[Install]\nWantedBy=default.target\n",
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
        }) // stop fadogen-stuck-pod.service fails
        .ssh_output(ok_ssh()) // revert: redeposit the ON rendering
        .ssh_output(ok_ssh()); // revert: daemon-reload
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
        ProjectTarget::Native,
        &mut steps,
    )
    .await
    .expect_err("the failed stop surfaces");

    let repo = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone());
    assert_eq!(
        repo.get_by_id(&alpha.id).await.unwrap().mode,
        DevMode::Container,
        "the project stays where the reconciliation can still reach it"
    );
    assert!(
        repo.has_container_projects().await.unwrap(),
        "the launch still reconciles the Machine for it"
    );
    // The copy went back to ON, so the running pod and the record agree.
    let reference =
        std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-stuck.pod")).unwrap();
    assert!(reference.contains("[Install]"));
    // No FPM was started for a project that never became native.
    assert!(
        !steps
            .steps
            .iter()
            .any(|step| matches!(step, PStep::EnsureFpm(_)))
    );
}

/// What systemd answers a `stop` of a service it never generated.
fn not_loaded() -> crate::infra::podman::CommandOutput {
    crate::infra::podman::CommandOutput {
        code: Some(5),
        stderr: "Unit fadogen-alpha-pod.service not loaded.".into(),
        ..Default::default()
    }
}

#[sqlx::test]
async fn a_pod_systemd_never_generated_does_not_hold_its_project(pool: SqlitePool) {
    // Quadlet refuses a file without failing the reload: the service of the
    // pod then does not exist, and nothing runs under its name. The project
    // returns to Native, whether its spec resolves or its tree is gone.
    for tree_is_gone in [false, true] {
        let (_unit_dir, unit_paths) = test_unit_paths();
        let slug = if tree_is_gone { "gone" } else { "alpha" };
        let alpha = create_project(&pool, slug, "8.5").await;
        let port = if tree_is_gone { 20778 } else { 20777 };
        claim_port(&pool, &alpha.id, port).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        projects::write_pod_copy(
            &unit_paths.reference_dir,
            slug,
            &projects::volume_key(&alpha.id).unwrap(),
            true,
        );
        if tree_is_gone {
            std::fs::remove_dir_all(&alpha.path).unwrap();
        }
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // deposit without [Install]
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(not_loaded()); // stop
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
            ProjectTarget::Native,
            &mut steps,
        )
        .await
        .unwrap_or_else(|failure| panic!("{slug} stays in its pod: {failure}"));

        let project =
            crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
                .get_by_id(&alpha.id)
                .await
                .unwrap();
        assert_eq!(project.mode, DevMode::Native, "{slug}");
        let pod_file = unit_paths.reference_dir.join(format!("fadogen-{slug}.pod"));
        let reference = std::fs::read_to_string(pod_file).unwrap();
        assert!(!reference.contains("[Install]"), "{slug}");
    }
}

#[sqlx::test]
async fn the_return_to_native_touches_no_native_service_but_its_own_fpm(pool: SqlitePool) {
    // No native service stops for a mode (ADR 0025): the way back only
    // switches the pod off, its deposited file and its volumes kept,
    // persists the mode, starts the PHP-FPM of the project's version if
    // it is not running, and points the Proxy local at it.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.5").await;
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
        .ssh_output(ok_ssh()) // batched deposit without [Install]
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // stop the pod service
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
        ProjectTarget::Native,
        &mut steps,
    )
    .await
    .expect("the gesture succeeds");

    assert_eq!(
        steps.steps,
        vec![PStep::EnsureFpm("8.5".into()), PStep::ApplyProxy]
    );
    let calls = podman.calls();
    assert_eq!(
        calls.last(),
        Some(&PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "stop",
            "fadogen-alpha-pod.service"
        ]))
    );
    // The pod's file stays deposited: coming back is a gesture that
    // switches it on again, not a redeposit from nothing (ADR 0025).
    let reference =
        std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha.pod")).unwrap();
    assert!(!reference.contains("[Install]"));
    assert!(
        !calls.contains(&PodmanCall::StopDefaultMachine),
        "the Machine is never stopped for a mode: {calls:?}"
    );
}

#[tokio::test]
async fn an_entry_stops_the_native_octane_server_before_the_pod_starts() {
    // One server for one project (ADR 0028): the native Octane server
    // holds the project's code and its admin port, so it goes down
    // before the pod is deposited and started.
    let (_dir, pool) = test_pool().await;
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = create_project(&pool, "octane-entry", "8.4").await;
    claim_port(&pool, &project.id, 20777).await;
    let repo = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone());
    repo.set_mode(&project.id, DevMode::Native).await.unwrap();
    repo.set_octane(&project.id, true).await.unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // restart the pod service
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        podman: Some(&podman),
        ..RecordingProjectSteps::default()
    };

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

    assert!(!steps.steps.contains(&PStep::StartNativeOctane));
    let stops = steps
        .steps
        .iter()
        .filter(|step| **step == PStep::StopNativeOctane)
        .count();
    assert_eq!(stops, 1, "{:?}", steps.steps);
    let calls = podman.calls();
    let restart = calls
        .iter()
        .position(|call| {
            call == &PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "restart",
                "fadogen-octane-entry-pod.service",
            ])
        })
        .expect("the pod is started");
    assert_eq!(steps.calls_at_native_octane.len(), 1);
    assert!(
        steps.calls_at_native_octane[0] <= restart,
        "the native server stopped after the pod started: {calls:?}"
    );
}

/// A Container-mode project with Octane `octane` coming back to Native,
/// its pod deposited ON: the steps and the Podman calls made when the
/// native Octane server moved.
async fn octane_return(octane: bool) -> (Vec<PStep>, Vec<usize>, Vec<PodmanCall>) {
    let (_dir, pool) = test_pool().await;
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = create_project(&pool, "octane-return", "8.5").await;
    claim_port(&pool, &project.id, 20777).await;
    crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .set_octane(&project.id, octane)
        .await
        .unwrap();
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-octane-return.pod"),
        format!(
            "# FadogenProject={}\n[Pod]\nPodName=fadogen-octane-return\n\n[Install]\nWantedBy=default.target\n",
            projects::volume_key(&project.id).unwrap()
        ),
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // batched deposit without [Install]
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // stop the pod service
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        podman: Some(&podman),
        ..RecordingProjectSteps::default()
    };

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
        ProjectTarget::Native,
        &mut steps,
    )
    .await
    .expect("the gesture succeeds");

    (steps.steps, steps.calls_at_native_octane, podman.calls())
}

#[tokio::test]
async fn a_return_starts_the_native_octane_server_once_the_pod_is_off() {
    // The pod's server holds the project until its stop lands: the
    // native one starts after it, then the proxy renders the project to
    // the native server (ADR 0028).
    let (steps, moved_at, calls) = octane_return(true).await;

    assert_eq!(
        steps,
        vec![
            PStep::EnsureFpm("8.5".into()),
            PStep::StartNativeOctane,
            PStep::ApplyProxy
        ]
    );
    assert_eq!(moved_at, vec![calls.len()]);
    assert_eq!(
        calls.last(),
        Some(&PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "stop",
            "fadogen-octane-return-pod.service"
        ]))
    );
}

#[tokio::test]
async fn a_return_without_octane_starts_no_native_server() {
    let (steps, moved_at, _) = octane_return(false).await;

    assert_eq!(
        steps,
        vec![PStep::EnsureFpm("8.5".into()), PStep::ApplyProxy]
    );
    assert!(moved_at.is_empty());
}

#[tokio::test]
async fn compiled_projects_switch_rebuild_and_return_without_php() {
    for (name, server, role) in [
        ("rust-entry", "laravel-rust", "rust"),
        ("go-entry", "laravel-go", "go"),
    ] {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = create_project(&pool, name, "7.4").await;
        claim_port(&pool, &project.id, 20777).await;
        sqlx::query("UPDATE projects SET server = ?, mode = 'native' WHERE id = ?")
            .bind(server)
            .bind(&project.id)
            .execute(&pool)
            .await
            .unwrap();
        let podman = (0..16).fold(ScriptedPodman::new(), |port, _| port.ssh_output(ok_ssh()));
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
        for _ in 0..2 {
            switch_project(
                &handles,
                &project.id,
                ProjectTarget::Container(true),
                &mut steps,
            )
            .await
            .unwrap();
            assert_eq!(
                project_mode(&pool, &project.id).await.unwrap(),
                DevMode::Container
            );
            assert!(
                unit_paths
                    .reference_dir
                    .join(format!("fadogen-{name}-{role}.container"))
                    .exists()
            );
        }
        let restart = PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "restart",
            &format!("fadogen-{name}-pod.service"),
        ]);
        assert_eq!(
            podman
                .calls()
                .iter()
                .filter(|call| **call == restart)
                .count(),
            2
        );
        switch_project(&handles, &project.id, ProjectTarget::Native, &mut steps)
            .await
            .unwrap();
        assert_eq!(
            project_mode(&pool, &project.id).await.unwrap(),
            DevMode::Native
        );
        assert!(
            !steps
                .steps
                .iter()
                .any(|step| matches!(step, PStep::EnsureFpm(_) | PStep::StartNativeOctane))
        );
    }
}
