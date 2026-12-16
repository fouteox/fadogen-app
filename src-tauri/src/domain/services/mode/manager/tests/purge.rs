use super::*;

/// A project going from Native into the Container mode on `platform`,
/// the Podman calls of a pod with no member scripted, the purge failing
/// when `purge_failure` says so.
async fn enter_on(
    name: &str,
    platform: Platform,
    purge_failure: Option<ServiceError>,
) -> (
    Result<ProjectSwitch>,
    Vec<PStep>,
    Option<(DevMode, Option<usize>)>,
    DevMode,
    crate::domain::projects::Project,
    usize,
) {
    let (_dir, pool) = test_pool().await;
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = create_project(&pool, name, "8.4").await;
    claim_port(&pool, &project.id, 20777).await;
    let repo = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone());
    repo.set_mode(&project.id, DevMode::Native).await.unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // restart the pod service
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        podman: Some(&podman),
        purge_failure,
        mode_read_at_purge: Some((&pool, project.id.clone())),
        ..RecordingProjectSteps::default()
    };

    let outcome = switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform,
        },
        &project.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await;

    let mode = repo.get_by_id(&project.id).await.unwrap().mode;
    (
        outcome,
        steps.steps,
        steps.seen_at_purge,
        mode,
        project,
        podman.calls().len(),
    )
}

/// A Container-mode project coming back to Native on `platform`, its
/// pod deposited ON, the purge failing when `purge_failure` says so.
async fn return_on(
    name: &str,
    platform: Platform,
    purge_failure: Option<ServiceError>,
) -> (
    Result<ProjectSwitch>,
    Vec<PStep>,
    Option<(DevMode, Option<usize>)>,
    DevMode,
    crate::domain::projects::Project,
    String,
) {
    let (_dir, pool) = test_pool().await;
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = create_project(&pool, name, "8.5").await;
    claim_port(&pool, &project.id, 20777).await;
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    std::fs::write(
        unit_paths.reference_dir.join(format!("fadogen-{name}.pod")),
        format!(
            "# FadogenProject={}\n[Pod]\nPodName=fadogen-{name}\n\n[Install]\nWantedBy=default.target\n",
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
        purge_failure,
        mode_read_at_purge: Some((&pool, project.id.clone())),
        ..RecordingProjectSteps::default()
    };

    let outcome = switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform,
        },
        &project.id,
        ProjectTarget::Native,
        &mut steps,
    )
    .await;

    let mode = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .get_by_id(&project.id)
        .await
        .unwrap()
        .mode;
    let reference =
        std::fs::read_to_string(unit_paths.reference_dir.join(format!("fadogen-{name}.pod")))
            .unwrap();
    (
        outcome,
        steps.steps,
        steps.seen_at_purge,
        mode,
        project,
        reference,
    )
}

#[tokio::test]
async fn a_translated_naming_purges_the_entry_before_its_mode_and_its_deposit() {
    // Under WSL the pod names the tree `/mnt/d/…`: a cache compiled
    // natively names paths the pod does not have (ADR 0014). The purge
    // runs once every refusal is behind, and before anything moves:
    // the project is still native and only the image check has run.
    let (outcome, steps, seen, mode, project, _) =
        enter_on("purged-entry", WINDOWS_X64, None).await;

    outcome.expect("the gesture succeeds");
    assert_eq!(
        steps,
        vec![
            PStep::EnsureRuntime,
            PStep::Probe("purged-entry".into()),
            PStep::PurgePathCaches(project.path.clone().into()),
            PStep::StopTunnel,
            PStep::StopNativeOctane,
            PStep::VerifyServing("purged-entry".into()),
            PStep::ApplyProxy,
        ]
    );
    assert_eq!(seen, Some((DevMode::Native, Some(1))));
    assert_eq!(mode, DevMode::Container);
}

#[tokio::test]
async fn a_purge_that_fails_refuses_the_entry_and_moves_nothing() {
    let (outcome, steps, _, mode, _, calls) =
        enter_on("refused-entry", WINDOWS_X64, Some(purge_refused())).await;

    assert!(
        matches!(outcome, Err(ServiceError::PathCachesNotPurged { .. })),
        "{outcome:?}"
    );
    assert_eq!(mode, DevMode::Native, "the project keeps its mode");
    assert_eq!(calls, 1, "nothing was deposited past the image check");
    assert!(!steps.contains(&PStep::StopTunnel));
    assert!(!steps.contains(&PStep::ApplyProxy));
}

#[tokio::test]
async fn a_translated_naming_purges_the_return_once_the_pod_is_stopped() {
    // The pod is verifiably off and the project still a container
    // project: nothing writes a cache any more, and the native side
    // does not serve it yet.
    let (outcome, steps, seen, mode, project, _) =
        return_on("purged-return", WINDOWS_X64, None).await;

    outcome.expect("the gesture succeeds");
    assert_eq!(
        steps,
        vec![
            PStep::PurgePathCaches(project.path.clone().into()),
            PStep::EnsureFpm("8.5".into()),
            PStep::ApplyProxy,
        ]
    );
    assert_eq!(seen, Some((DevMode::Container, Some(3))));
    assert_eq!(mode, DevMode::Native);
}

#[tokio::test]
async fn a_purge_that_fails_on_the_return_leaves_a_container_project_switched_off() {
    // One of the three states of ADR 0025, whole: the row says
    // Container, the copy says OFF, the pod is stopped and the proxy
    // renders the 404 page. The next native gesture purges again.
    let (outcome, steps, _, mode, _, reference) =
        return_on("refused-return", WINDOWS_X64, Some(purge_refused())).await;

    assert!(
        matches!(outcome, Err(ServiceError::PathCachesNotPurged { .. })),
        "{outcome:?}"
    );
    assert_eq!(mode, DevMode::Container);
    assert!(!reference.contains("[Install]"));
    assert_eq!(
        steps,
        vec![
            PStep::PurgePathCaches(
                std::env::temp_dir()
                    .join("fadogen-mode-tests")
                    .join("refused-return")
            ),
            PStep::ApplyProxy,
        ]
    );
}

#[tokio::test]
async fn the_path_identity_purges_in_neither_direction() {
    for platform in [Platform::MACOS_ARM64, LINUX_X64] {
        let (outcome, steps, ..) = enter_on("identity-entry", platform, None).await;
        outcome.expect("the entry succeeds");
        assert!(
            !steps
                .iter()
                .any(|step| matches!(step, PStep::PurgePathCaches(_))),
            "{platform:?}: {steps:?}"
        );
        let (outcome, steps, ..) = return_on("identity-return", platform, None).await;
        outcome.expect("the return succeeds");
        assert!(
            !steps
                .iter()
                .any(|step| matches!(step, PStep::PurgePathCaches(_))),
            "{platform:?}: {steps:?}"
        );
    }
}

#[sqlx::test]
async fn a_birth_under_a_translated_naming_purges_what_its_generation_compiled(pool: SqlitePool) {
    // The generation ran on the host: Symfony's skeleton clears, and so
    // compiles, its cache there. The row is born Container already.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = create_project(&pool, "purged-birth", "8.4").await;
    claim_port(&pool, &project.id, 20777).await;
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // restart the pod service
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        podman: Some(&podman),
        mode_read_at_purge: Some((&pool, project.id.clone())),
        ..RecordingProjectSteps::default()
    };

    switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: WINDOWS_X64,
        },
        &project.id,
        ProjectTarget::at_birth(DevMode::Container, None, NativeBuilds::all_served())
            .expect("a birth gesture"),
        &mut steps,
    )
    .await
    .expect("the birth gesture succeeds");

    assert!(
        steps
            .steps
            .contains(&PStep::PurgePathCaches(project.path.clone().into())),
        "{:?}",
        steps.steps
    );
    assert_eq!(steps.seen_at_purge, Some((DevMode::Container, Some(1))));
}

#[sqlx::test]
async fn switching_on_a_project_already_in_the_container_mode_purges_nothing(pool: SqlitePool) {
    // Switched off, the project was served by nothing: no side compiled
    // anything the pod would not read as its own.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = create_project(&pool, "already-in", "8.4").await;
    claim_port(&pool, &project.id, 20777).await;
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // restart the pod service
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
            platform: WINDOWS_X64,
        },
        &project.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect("the gesture succeeds");

    assert!(
        !steps
            .steps
            .iter()
            .any(|step| matches!(step, PStep::PurgePathCaches(_))),
        "{:?}",
        steps.steps
    );
}

#[sqlx::test]
async fn a_native_gesture_on_a_native_project_purges_nothing(pool: SqlitePool) {
    // No pod served it: what its tree holds, the host side compiled.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = create_project(&pool, "native-stays", "8.5").await;
    claim_port(&pool, &project.id, 20777).await;
    crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .set_mode(&project.id, DevMode::Native)
        .await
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
            platform: WINDOWS_X64,
        },
        &project.id,
        ProjectTarget::Native,
        &mut steps,
    )
    .await
    .expect("the gesture succeeds");

    assert_eq!(
        steps.steps,
        vec![PStep::EnsureFpm("8.5".into()), PStep::ApplyProxy]
    );
}

#[tokio::test]
async fn the_degraded_return_purges_before_its_mode_too() {
    // A spec that cannot resolve still switches off from the deposited
    // identity, and the project still becomes native there: the purge
    // holds that mode back the same way.
    for purge_failure in [None, Some(purge_refused())] {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = create_project(&pool, "degraded-return", "8.5").await;
        claim_port(&pool, &project.id, 20777).await;
        let env = std::path::Path::new(&project.path).join(".env");
        let _ = std::fs::remove_file(&env);
        std::fs::create_dir_all(&env).unwrap();
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-degraded-return.pod"),
            "[Pod]\nPodName=fadogen-degraded-return\n\n[Install]\nWantedBy=default.target\n",
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // redeposit, stripped
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // stop the pod service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let fails = purge_failure.is_some();
        let mut steps = RecordingProjectSteps {
            podman: Some(&podman),
            purge_failure,
            mode_read_at_purge: Some((&pool, project.id.clone())),
            ..RecordingProjectSteps::default()
        };

        let outcome = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: WINDOWS_X64,
            },
            &project.id,
            ProjectTarget::Native,
            &mut steps,
        )
        .await;
        std::fs::remove_dir(&env).unwrap();

        let mode = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .get_by_id(&project.id)
            .await
            .unwrap()
            .mode;
        assert_eq!(steps.seen_at_purge, Some((DevMode::Container, Some(3))));
        if fails {
            assert!(
                matches!(outcome, Err(ServiceError::PathCachesNotPurged { .. })),
                "{outcome:?}"
            );
            assert_eq!(mode, DevMode::Container);
            assert_eq!(
                steps.steps,
                vec![
                    PStep::PurgePathCaches(project.path.clone().into()),
                    PStep::ApplyProxy
                ]
            );
        } else {
            outcome.expect("the degraded return succeeds");
            assert_eq!(mode, DevMode::Native);
            assert_eq!(
                steps.steps,
                vec![
                    PStep::PurgePathCaches(project.path.clone().into()),
                    PStep::EnsureFpm("8.5".into()),
                    PStep::ApplyProxy,
                ]
            );
        }
    }
}
