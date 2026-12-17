use super::*;

#[test]
fn only_a_project_created_in_container_mode_gets_a_birth_gesture() {
    assert_eq!(
        ProjectTarget::at_birth(
            DevMode::Container,
            Some(CacheEngine::Valkey),
            NativeBuilds::all_served()
        ),
        Some(ProjectTarget::Born {
            cache: Some(CacheEngine::Valkey),
            native_builds: NativeBuilds::all_served(),
        })
    );
    assert_eq!(
        ProjectTarget::at_birth(DevMode::Container, None, NativeBuilds::all_served()),
        Some(ProjectTarget::Born {
            cache: None,
            native_builds: NativeBuilds::all_served(),
        })
    );
    assert_eq!(
        ProjectTarget::at_birth(
            DevMode::Native,
            Some(CacheEngine::Valkey),
            NativeBuilds::all_served()
        ),
        None
    );
}

#[sqlx::test]
async fn the_birth_gesture_deposits_the_pod_switched_on_and_starts_it(pool: SqlitePool) {
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // batched deposit of the pod and its member
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // restart fadogen-alpha-pod.service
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
        ProjectTarget::at_birth(DevMode::Container, None, NativeBuilds::all_served())
            .expect("a birth gesture"),
        &mut steps,
    )
    .await
    .expect("the birth gesture succeeds");

    let calls = podman.calls();
    assert_eq!(calls.len(), 4);
    assert!(matches!(&calls[1], PodmanCall::Ssh { stdin: Some(_), .. }));
    assert_eq!(
        calls[3],
        PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "restart",
            "fadogen-alpha-pod.service"
        ])
    );
    let reference =
        std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha.pod")).unwrap();
    assert!(reference.contains("[Install]\nWantedBy=default.target"));
    assert!(
        crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .get_by_id(&alpha.id)
            .await
            .unwrap()
            .container_born_on
    );
}

#[sqlx::test]
async fn switch_project_on_sweeps_a_ghost_copy_before_depositing(pool: SqlitePool) {
    // A reference copy left under this slug by a failed orphan cleanup
    // carries ANOTHER identity: depositing over it would adopt the
    // ghost's still-running workload, the copy would then identify
    // THIS project and the sweeps would stop classifying the pod as a
    // ghost. The serialized orphan sweep runs first, and only then does
    // the gesture deposit its own rendering (review of PR #63).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "ghostgate", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-ghostgate.pod"),
        "# FadogenProject=deadbeef\n[Pod]\nPodName=fadogen-ghostgate\n\n[Install]\nWantedBy=default.target\n",
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // sweep: stop the ghost pod service
        .ssh_output(ok_ssh()) // sweep: rm -f the ghost file
        .ssh_output(ok_ssh()) // sweep: daemon-reload
        .ssh_output(ok_ssh()) // batched deposit of the pod and its member
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // restart fadogen-ghostgate-pod.service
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
    // The ghost family is stopped and removed BEFORE any deposit.
    assert_eq!(
        calls[1],
        PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "stop",
            "fadogen-ghostgate-pod.service"
        ])
    );
    assert_eq!(
        calls[2],
        PodmanCall::ssh(&[
            "rm",
            "-f",
            "~/.config/containers/systemd/'fadogen-ghostgate.pod'",
        ])
    );
    assert_eq!(
        calls[3],
        PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
    );
    // The gesture then deposits its own rendering and starts it.
    assert!(matches!(&calls[4], PodmanCall::Ssh { stdin: Some(_), .. }));
    assert_eq!(
        calls[6],
        PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "restart",
            "fadogen-ghostgate-pod.service",
        ])
    );
    // The copy now records the LIVING identity, switched on.
    assert!(
        projects::project_is_switched_on(
            &unit_paths.reference_dir,
            "ghostgate",
            &projects::volume_key(&alpha.id).unwrap(),
        )
        .unwrap()
    );
}
