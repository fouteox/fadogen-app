use super::*;

#[tokio::test]
async fn a_changed_standalone_rendering_is_restarted_not_started() {
    // A Fadogen release bumps a pinned tag: the Machine may still run
    // the old Unit's container (a cold boot, a previous
    // session), and `systemctl start` on an active service replaces
    // nothing, the old image would run indefinitely. A standalone
    // container whose rendering differs from its reference copy is
    // restarted instead, so the release reconciliation of ADR 0015
    // reaches the static catalog too (review of PR #62).
    let dir = tempfile::tempdir().unwrap();
    let units = test_units();
    std::fs::write(
        dir.path().join("standalone.container"),
        "[Container]\nImage=docker.io/library/test:0.9\n",
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit
        .ssh_output(ok_output("")) // daemon-reload
        .ssh_output(ok_output("")); // restart standalone.service
    let outcome = deposit_and_start(&podman, &units, dir.path(), None)
        .await
        .expect("the rollout succeeds");
    assert!(outcome.first_failure.is_none());
    assert_eq!(
        podman.calls()[2],
        PodmanCall::ssh(&["systemctl", "--user", "restart", "standalone.service"])
    );
    // The successful restart advances the copy: the reconciliation is
    // recorded as done.
    let standalone_rendering = units
        .iter()
        .find(|unit| unit.file_name() == "standalone.container")
        .expect("the standalone container in the test units")
        .render();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("standalone.container")).unwrap(),
        standalone_rendering
    );
}

#[tokio::test]
async fn a_standalone_missing_its_copy_is_restarted_and_records_it() {
    // An earlier rollout may have deposited and started the unit and
    // then failed to write its host copy, the state
    // a_failed_reference_write_marks_the_unit_failed_and_records_the_rest
    // tolerates. The service can then be active on an unknowable
    // rendering: `start` would reload nothing, and the freshly written
    // copy would hide the pending reconciliation for good (review of
    // PR #62). A missing copy is pending reconciliation: restart, and
    // record the rendering only once the restart succeeded.
    let dir = tempfile::tempdir().unwrap();
    let units = test_units();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit
        .ssh_output(ok_output("")) // daemon-reload
        .ssh_output(ok_output("")); // restart standalone.service
    let outcome = deposit_and_start(&podman, &units, dir.path(), None)
        .await
        .expect("the rollout succeeds");
    assert!(outcome.first_failure.is_none());
    assert_eq!(
        podman.calls()[2],
        PodmanCall::ssh(&["systemctl", "--user", "restart", "standalone.service"])
    );
    assert!(dir.path().join("standalone.container").is_file());
}

#[tokio::test]
async fn a_failed_standalone_restart_keeps_the_copy_pending() {
    // The restart failed: the running container may still be the old
    // one. An advanced copy would read as unchanged next launch and the
    // reconciliation would never be retried, the same residue the pods
    // avoid with their applied marker.
    let dir = tempfile::tempdir().unwrap();
    let units = test_units();
    let old_copy = "[Container]\nImage=docker.io/library/test:0.9\n";
    std::fs::write(dir.path().join("standalone.container"), old_copy).unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit
        .ssh_output(ok_output("")) // daemon-reload
        .ssh_output(failed_output("start request repeated too quickly")); // restart fails
    let outcome = deposit_and_start(&podman, &units, dir.path(), None)
        .await
        .expect("only a broken boundary aborts");
    assert!(matches!(
        outcome.first_failure,
        Some(ServiceError::UnitFailed { name, .. }) if name == "standalone.service"
    ));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("standalone.container")).unwrap(),
        old_copy
    );
}

#[tokio::test]
async fn an_unchanged_standalone_rendering_is_started_not_restarted() {
    // The reference copy already records the exact rendering: nothing
    // may be running on an older definition, and a restart would
    // needlessly recycle a healthy running container at every launch.
    let dir = tempfile::tempdir().unwrap();
    let units = test_units();
    let standalone_rendering = units
        .iter()
        .find(|unit| unit.file_name() == "standalone.container")
        .expect("the standalone container in the test units")
        .render();
    std::fs::write(
        dir.path().join("standalone.container"),
        standalone_rendering,
    )
    .unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit (no inventory: both files written)
        .ssh_output(ok_output("")) // daemon-reload
        .ssh_output(ok_output("")); // start standalone.service
    deposit_and_start(&podman, &units, dir.path(), None)
        .await
        .expect("the rollout succeeds");
    assert_eq!(
        podman.calls()[2],
        PodmanCall::ssh(&["systemctl", "--user", "start", "standalone.service"])
    );
}

#[tokio::test]
async fn deposit_starts_standalone_containers_only_never_pods_or_their_members() {
    let dir = tempfile::tempdir().unwrap();
    let mut member =
        ContainerUnit::new("web-php", PinnedImage::new("docker.io/library/test", "1.0"));
    member.pod = Some("web".into());
    let units: Vec<Unit> = vec![
        NetworkUnit::new("fadogen").into(),
        PodUnit::new("web").into(),
        member.into(),
        container("standalone"),
    ];
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit of the 4 files
        .ssh_output(ok_output("")) // daemon-reload
        .ssh_output(ok_output("")); // restart of the standalone container only

    deposit_and_start(&podman, &units, dir.path(), None)
        .await
        .unwrap();

    // The pod is never started by the app (systemd alone brings enabled
    // pods back, ADR 0017) and a member is driven by its pod's service:
    // the only gesture is the standalone container's.
    let calls = podman.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        calls.last(),
        Some(&PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "restart",
            "standalone.service"
        ]))
    );
}

#[tokio::test]
async fn a_failing_container_start_does_not_block_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let units = vec![
        NetworkUnit::new("fadogen").into(),
        container("standalone"),
        container("other"),
    ];
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit of the 3 files
        .ssh_output(ok_output("")) // daemon-reload
        .ssh_output(failed_output("the container exploded")) // restart standalone
        .ssh_output(ok_output("")); // restart other

    let outcome = deposit_and_start(&podman, &units, dir.path(), None)
        .await
        .expect("only a broken boundary aborts");

    assert!(matches!(
        outcome.first_failure,
        Some(ServiceError::UnitFailed { name, detail })
            if name == "standalone.service" && detail.contains("exploded")
    ));
    // A failed start is not a failed deposit: the files landed.
    assert!(outcome.failed_files.is_empty());
    // The second container was still driven.
    assert_eq!(
        podman.calls().last(),
        Some(&PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "restart",
            "other.service"
        ]))
    );
}
