use super::*;

#[sqlx::test]
async fn a_birth_follows_the_native_builds_its_creation_read(pool: SqlitePool) {
    // The creation already planned on the answer, installing no native
    // Garage and creating no bucket: a birth that asked again and got
    // no answer would deposit a pod without the member the project was
    // created to run on. The platform double below would answer "all
    // served", and is never asked.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_storing_on_s3(&pool, "newborn").await;
    claim_port(&pool, &project.id, 20780).await;
    let active = crate::infra::podman::CommandOutput {
        code: Some(0),
        stdout: "active\n".into(),
        stderr: String::new(),
    };
    let status = || crate::infra::podman::CommandOutput {
        code: Some(0),
        stdout: "563e1ac825ee3323  newborn  127.0.0.1:3901  NO ROLE ASSIGNED\n".into(),
        stderr: String::new(),
    };
    let mut podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists: php
        .ssh_output(ok_ssh()) // image exists: garage
        .ssh_output(ok_ssh()) // the configuration
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart of the pod
        .ssh_output(active)
        .ssh_output(status())
        .ssh_output(status());
    for _ in 0..7 {
        podman = podman.ssh_output(ok_ssh());
    }
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps::default();
    let birth = ProjectTarget::at_birth(
        DevMode::Container,
        None,
        NativeBuilds {
            garage: false,
            ..NativeBuilds::all_served()
        },
    )
    .expect("a birth gesture");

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
        birth,
        &mut steps,
    )
    .await
    .expect("the gesture succeeds");

    assert!(steps.asked.is_empty(), "{:?}", steps.asked);
    assert!(
        unit_paths
            .reference_dir
            .join("fadogen-newborn-garage.container")
            .exists(),
        "the member the creation counted on is deposited"
    );
    // The birth made what it was owed durable before anything else: had
    // it failed before this deposit, the launch pass would still have
    // known. The deposited copy decides from here, and the next
    // resolution consumes the token.
    let owed = |member| {
        crate::domain::services::mode::member_owed::is_owed(
            &unit_paths.reference_dir,
            "newborn",
            &projects::volume_key(&project.id).unwrap(),
            member,
        )
        .unwrap()
    };
    assert!(owed(
        crate::domain::services::mode::member_owed::SharedMember::Garage
    ));
    projects::resolve_project_pods(
        &pool,
        &unit_paths.reference_dir,
        &unit_paths.php_settings_root,
    )
    .await
    .unwrap();
    assert!(!owed(
        crate::domain::services::mode::member_owed::SharedMember::Garage
    ));
}

#[sqlx::test]
async fn a_service_the_env_starts_using_during_a_probe_is_asked_about_too(pool: SqlitePool) {
    // The probe runs with the lock released. A `.env` saved meanwhile,
    // from Typesense to Garage here, is what the resolution then reads:
    // an answer that never covered Garage must not deposit the pod
    // without it, so the gesture asks again, about both.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_storing_on_s3(&pool, "resaved").await;
    claim_port(&pool, &project.id, 20781).await;
    let env = std::path::Path::new(&project.path).join(".env");
    let storing = std::fs::read_to_string(&env).unwrap();
    std::fs::write(
        &env,
        "SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\n\
         TYPESENSE_API_KEY=fadogen-typesense-key\n",
    )
    .unwrap();
    let active = crate::infra::podman::CommandOutput {
        code: Some(0),
        stdout: "active\n".into(),
        stderr: String::new(),
    };
    let status = || crate::infra::podman::CommandOutput {
        code: Some(0),
        stdout: "563e1ac825ee3323  resaved  127.0.0.1:3901  NO ROLE ASSIGNED\n".into(),
        stderr: String::new(),
    };
    let mut podman = ScriptedPodman::new();
    for _ in 0..6 {
        podman = podman.ssh_output(ok_ssh());
    }
    podman = podman
        .ssh_output(active)
        .ssh_output(status())
        .ssh_output(status());
    for _ in 0..7 {
        podman = podman.ssh_output(ok_ssh());
    }
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        native_builds: Some(NativeBuilds {
            typesense: false,
            garage: false,
            ..NativeBuilds::all_served()
        }),
        env_saved_meanwhile: Some((env, storing)),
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

    use crate::domain::services::mode::native_plan::SharedUse;
    assert_eq!(
        steps.asked,
        [
            SharedUse {
                typesense: true,
                garage: false,
            },
            SharedUse {
                typesense: true,
                garage: true,
            },
        ]
    );
    let deposited = |name: &str| unit_paths.reference_dir.join(name).exists();
    assert!(deposited("fadogen-resaved-garage.container"));
    assert!(!deposited("fadogen-resaved-typesense.container"));
}

#[sqlx::test]
async fn a_newer_gesture_completed_during_the_probe_supersedes_this_one(pool: SqlitePool) {
    // The probe runs with the lock released and before this gesture has
    // recorded its own revision. An OFF that completes meanwhile is the
    // newer decision: resuming would switch the pod back on over it.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_storing_on_s3(&pool, "overtaken").await;
    let podman = ScriptedPodman::new();
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        intent_read_while_asked: Some((&pool, project.id.clone())),
        newer_off_while_asked: true,
        native_builds: Some(NativeBuilds {
            garage: false,
            ..NativeBuilds::all_served()
        }),
        ..RecordingProjectSteps::default()
    };

    let outcome = switch_project(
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
    .await;

    assert!(
        matches!(outcome, Err(ServiceError::GestureSuperseded)),
        "{outcome:?}"
    );
    assert!(podman.calls().is_empty());
    assert!(
        !projects::birth_state(&pool, &project.id).await.unwrap().0,
        "the newer OFF stands"
    );
    use crate::domain::services::mode::member_owed::{SharedMember, is_owed};
    assert!(
        !is_owed(
            &unit_paths.reference_dir,
            "overtaken",
            &projects::volume_key(&project.id).unwrap(),
            SharedMember::Garage,
        )
        .unwrap(),
        "the stale platform answer must not leave the next switch a Garage token"
    );
}

#[sqlx::test]
async fn a_question_that_cannot_be_put_refuses_the_switch_on(pool: SqlitePool) {
    // An unreadable `.env` here and a readable one a moment later, at
    // the resolution, would deposit the pod under "all served" without
    // the member it needs. The gesture refuses instead, before its ON
    // intent is durable and before the Engine is touched.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_storing_on_s3(&pool, "unasked").await;
    let env = std::path::Path::new(&project.path).join(".env");
    std::fs::remove_file(&env).unwrap();
    std::fs::create_dir(&env).unwrap();
    let podman = ScriptedPodman::new();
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
        &project.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect_err("the gesture refuses");

    assert!(steps.steps.is_empty(), "{:?}", steps.steps);
    assert!(!projects::birth_state(&pool, &project.id).await.unwrap().0);
}
