use super::*;

#[sqlx::test]
async fn an_internal_reconciliation_of_a_native_project_touches_nothing(pool: SqlitePool) {
    // The internal redeposit follows the project's mode (ADR 0025): a
    // project that went Native has no pod to reconcile, the Machine is
    // never touched, and no port is allocated behind the user's back.
    // The refusal is data, not an error, read under the lock, so the
    // caller stays atomic across a concurrent gesture and decides what
    // the refusal means (review of PR #63).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .set_mode(&alpha.id, DevMode::Native)
        .await
        .expect("the project went native");
    let podman = ScriptedPodman::new();
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps::default();

    let outcome = switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        },
        &alpha.id,
        ProjectTarget::ContainerRecorded,
        &mut steps,
    )
    .await
    .expect("the refusal is data, not an error");

    assert_eq!(outcome, ProjectSwitch::NotInContainerMode);
    assert!(podman.calls().is_empty());
    assert!(steps.steps.is_empty());
    let row = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .get_by_id(&alpha.id)
        .await
        .unwrap();
    assert_eq!(row.container_port, None);
}

#[sqlx::test]
async fn switch_project_on_refuses_when_the_pull_fails_and_mutates_nothing(pool: SqlitePool) {
    // The pre-pull runs before any mutation (ADR 0015): a registry
    // unreachable refuses the gesture, nothing is deposited and the
    // desired state stays what it was.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    let podman = ScriptedPodman::new()
        .ssh_output(absent_ssh()) // image exists php: missing
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(125),
            stderr: "pinging container registry: connection refused".into(),
            ..Default::default()
        }); // pull fails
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
    .expect_err("a failed pull refuses the gesture");

    assert!(matches!(err, ServiceError::ImagePullFailed { .. }));
    assert_eq!(steps.steps, vec![PStep::EnsureRuntime]);
    assert_eq!(podman.calls().len(), 2);
    assert!(!unit_paths.reference_dir.join("fadogen-alpha.pod").exists());
}

#[sqlx::test]
async fn switch_project_on_refuses_when_the_write_probe_fails(pool: SqlitePool) {
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    let podman = ScriptedPodman::new().ssh_output(ok_ssh()); // image exists php
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        probe_failure: Some(ServiceError::WriteProbeFailed {
            path: "/Users/dev/projects/alpha".into(),
            detail: "permission denied".into(),
        }),
        ..Default::default()
    };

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
    .expect_err("a failed probe refuses the gesture");

    assert!(matches!(err, ServiceError::WriteProbeFailed { .. }));
    // The probe ran, then nothing mutated: no deposit, no proxy.
    assert_eq!(
        steps.steps,
        vec![PStep::EnsureRuntime, PStep::Probe("alpha".into())]
    );
    assert_eq!(podman.calls().len(), 1);
    assert!(!unit_paths.reference_dir.join("fadogen-alpha.pod").exists());
}
