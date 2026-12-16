use super::*;

#[sqlx::test]
async fn a_garage_configuration_that_cannot_be_written_deposits_no_member(pool: SqlitePool) {
    // No launch and no Machine boot writes that file: a member landed
    // without it would crash-loop until the next gesture (ADR 0025).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_storing_on_s3(&pool, "unwritten").await;
    claim_port(&pool, &project.id, 20779).await;
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists: php
        .ssh_output(ok_ssh()) // image exists: garage
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(125),
            stdout: String::new(),
            stderr: "no space left on device".into(),
        });
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        native_builds: Some(NativeBuilds {
            garage: false,
            ..NativeBuilds::all_served()
        }),
        ..RecordingProjectSteps::default()
    };

    let failure = switch_project(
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
    .expect_err("the gesture surfaces the refusal");

    assert!(
        failure.to_string().contains("no space left on device"),
        "{failure}"
    );
    assert_eq!(podman.calls().len(), 3, "nothing was deposited nor started");
    assert!(
        !unit_paths
            .reference_dir
            .join("fadogen-unwritten-garage.container")
            .exists()
    );
    // The gesture's answer outlives its failure: the launch pass, which
    // asks nothing, still resolves the pod with its member, where it
    // would otherwise have deposited it without one for good.
    let pods = projects::resolve_project_pods(
        &pool,
        &unit_paths.reference_dir,
        &unit_paths.php_settings_root,
    )
    .await
    .unwrap()
    .pods;
    assert!(pods[0].garage_member.is_some());
}

#[sqlx::test]
async fn a_switch_on_whose_pod_does_not_serve_fails_and_records_nothing_applied(pool: SqlitePool) {
    // Issue #362: the pod's service started, the network it joins did
    // not. The gesture names the unit instead of reporting success, and
    // leaves no applied marker, so the next launch comes back to it.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // batched deposit of the pod and its member
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart fadogen-alpha-pod.service
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(3),
            stdout: "active\ninactive\n".into(),
            stderr: String::new(),
        }); // is-active of the PHP member and the network
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        verify_serving_for_real: true,
        ..RecordingProjectSteps::default()
    };

    let failure = switch_project(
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
    .expect_err("a pod that does not serve fails the gesture");

    assert!(
        matches!(&failure, ServiceError::UnitFailed { name, .. } if name == "fadogen-network.service"),
        "{failure:?}"
    );
    assert_eq!(
        podman.calls()[4],
        PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "is-active",
            "fadogen-alpha-php.service",
            "fadogen-network.service",
        ])
    );
    assert!(!projects::has_applied_marker(&unit_paths.reference_dir, "alpha").unwrap());
    // The proxy still follows the recorded state, like after any
    // failure past the deposit.
    assert_eq!(steps.steps.last(), Some(&PStep::ApplyProxy));
}

#[sqlx::test]
async fn switch_project_on_deposits_with_install_reloads_then_starts(pool: SqlitePool) {
    // Switching a project on IS the enablement gesture of ADR 0017:
    // redeposit the pod file WITH its [Install] section, daemon-reload,
    // then explicitly start the pod's service, the reload never starts
    // anything. The reference copy then carries the desired state for
    // every later redeposit, and the Caddyfile follows it.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // batched deposit of the pod and its member
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // restart fadogen-alpha-pod.service (no marker yet)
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
    assert_eq!(calls.len(), 4);
    assert_eq!(
        calls[0],
        PodmanCall::ssh(&[
            "podman",
            "image",
            "exists",
            "docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4",
        ])
    );
    // The shared network rides in the batch of the pod that joins it,
    // ahead of it: on a Machine no launch has reconciled, nothing else
    // deposits it, and the generator refuses a pod whose network is
    // missing.
    let PodmanCall::Ssh {
        stdin: Some(script),
        ..
    } = &calls[1]
    else {
        panic!(
            "the deposit is one script on standard input: {:?}",
            calls[1]
        );
    };
    let script = String::from_utf8_lossy(script);
    let network = units::delivered_units_on(Channel::Machine);
    assert_eq!(network.len(), 1);
    let network_at = script
        .find(&format!("'{}'", network[0].file_name()))
        .expect("the network file is in the batch");
    assert!(script.contains(&network[0].render()));
    let pod_at = script
        .find("'fadogen-alpha.pod'")
        .expect("the pod file is in the batch");
    assert!(network_at < pod_at);
    assert!(unit_paths.reference_dir.join("fadogen.network").is_file());
    assert_eq!(
        calls[2],
        PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
    );
    // No applied marker yet: the reconciliation gesture is a restart (a
    // cold-booted instance gets recycled onto the fresh files; identical
    // to a start on a stopped pod).
    assert_eq!(
        calls[3],
        PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "restart",
            "fadogen-alpha-pod.service"
        ])
    );
    // The images were ensured, then the write probe ran; the mutation
    // superseded any in-flight startup snapshot, a pending startup
    // rollout must not redeposit its older desired state over this
    // gesture (review of PR #63), then the proxy followed the new
    // desired state.
    assert_eq!(
        steps.steps,
        vec![
            // The Engine and the Machine are made ready on demand, by
            // the first project that needs them (ADR 0025), then the
            // images are ensured, the write probe runs, the project's
            // tunnel goes down (its Caddyfile is PHP-FPM only), the
            // started pod is checked to serve, and the proxy follows
            // the new desired state.
            PStep::EnsureRuntime,
            PStep::Probe("alpha".into()),
            PStep::StopTunnel,
            PStep::VerifyServing("alpha".into()),
            PStep::ApplyProxy
        ]
    );
    // The explicit gesture made its decision durable in the birth flag
    // first: a copy-less resolution after any later failure births the
    // project exactly as asked (review of PR #63).
    assert!(
        crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .get_by_id(&alpha.id)
            .await
            .unwrap()
            .container_born_on
    );
    // The reference copy IS the desired state (ADR 0017).
    let reference =
        std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha.pod")).unwrap();
    assert!(reference.contains("[Install]\nWantedBy=default.target"));
    assert!(
        projects::project_is_switched_on(
            &unit_paths.reference_dir,
            "alpha",
            &projects::volume_key(&alpha.id).unwrap(),
        )
        .unwrap()
    );
    assert!(
        unit_paths
            .reference_dir
            .join("fadogen-alpha.applied")
            .is_file()
    );
}
