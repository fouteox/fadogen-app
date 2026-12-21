use super::*;

#[tokio::test]
async fn a_failed_remote_deposit_leaves_no_reference_copy() {
    // The host reference copy is the record of what is actually
    // deposited: the change detection compares the rendered Units
    // against it, so writing it before the remote write would classify
    // a transiently failed deposit as applied, the retry on the next
    // launch would then skip the reconciliation restart and leave the
    // running pod on the old configuration. One batched write, one
    // failure: `set -e` stopped somewhere unknowable, so EVERY file of
    // the batch stays unconfirmed, copies untouched.
    let dir = tempfile::tempdir().unwrap();
    let units: Vec<Unit> = vec![
        NetworkUnit::new("fadogen").into(),
        ContainerUnit::new(
            "standalone",
            PinnedImage::new("docker.io/library/alpine", "3.22"),
        )
        .into(),
    ];
    let podman = ScriptedPodman::new()
        .ssh_output(failed_output("disk full")) // batched deposit fails
        .ssh_output(ok_output("")); // daemon-reload
    let outcome = deposit_and_start(&podman, &units, dir.path(), None)
        .await
        .expect("only a broken boundary aborts");
    assert!(matches!(
        outcome.first_failure,
        Some(ServiceError::UnitFailed { name, detail })
            if name == "fadogen.network, standalone.container" && detail.contains("disk full")
    ));
    assert!(outcome.failed_files.contains("fadogen.network"));
    assert!(outcome.failed_files.contains("standalone.container"));
    assert!(!dir.path().join("fadogen.network").exists());
    assert!(!dir.path().join("standalone.container").exists());
}

#[tokio::test]
async fn a_failed_reference_write_marks_the_unit_failed_and_records_the_rest() {
    // The reference copies are the stop inventory: a host write
    // failing (disk full) after the remote rollout succeeded
    // must not abort the remaining copies, and the failed file must
    // surface in the outcome so the caller never starts a pod missing
    // from the inventory.
    let dir = tempfile::tempdir().unwrap();
    let units: Vec<Unit> = vec![
        NetworkUnit::new("fadogen").into(),
        ContainerUnit::new(
            "standalone",
            PinnedImage::new("docker.io/library/alpine", "3.22"),
        )
        .into(),
    ];
    // A directory under the first file's name: the host write fails.
    std::fs::create_dir(dir.path().join("fadogen.network")).unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit
        .ssh_output(ok_output("")) // daemon-reload
        .ssh_output(ok_output("")); // restart standalone.service (no copy yet)
    let outcome = deposit_and_start(&podman, &units, dir.path(), None)
        .await
        .expect("only a broken boundary aborts");
    assert!(matches!(
        outcome.first_failure,
        Some(ServiceError::UnitFailed { name, .. }) if name == "fadogen.network"
    ));
    assert!(outcome.failed_files.contains("fadogen.network"));
    // The later copy was still recorded, and the atomic write leaves no
    // temporary residue behind.
    assert!(dir.path().join("standalone.container").is_file());
    assert!(!dir.path().join("standalone.container.tmp").exists());
}

#[tokio::test]
async fn a_failed_daemon_reload_leaves_no_reference_copy() {
    // The remote writes landed but systemd never re-read them: the
    // generated definitions still are the old ones, so recording the
    // new rendering as applied would skip the reconciliation restart
    // after the next successful deposit + reload.
    let dir = tempfile::tempdir().unwrap();
    let units: Vec<Unit> = vec![
        NetworkUnit::new("fadogen").into(),
        ContainerUnit::new(
            "standalone",
            PinnedImage::new("docker.io/library/alpine", "3.22"),
        )
        .into(),
    ];
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit
        .ssh_output(failed_output("dbus timeout")); // daemon-reload
    let err = deposit_and_start(&podman, &units, dir.path(), None)
        .await
        .expect_err("the failed reload surfaces");
    assert!(matches!(err, ServiceError::MachineUnavailable(_)));
    assert!(!dir.path().join("fadogen.network").exists());
    assert!(!dir.path().join("standalone.container").exists());
}

#[tokio::test]
async fn a_failing_deposit_surfaces_as_unit_failed_without_blocking_the_others() {
    // The batch fails as one: what it does NOT block are the Units the
    // short-circuit kept out of it, their recorded state is proven on
    // both sides, and their launch gesture still runs.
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
    let inventory: std::collections::HashSet<String> =
        std::iter::once("standalone.container".to_string()).collect();
    let podman = ScriptedPodman::new()
        .ssh_output(failed_output("read-only file system")) // batched deposit of fadogen.network
        .ssh_output(ok_output("")) // daemon-reload
        .ssh_output(ok_output("")); // start standalone.service

    let outcome = deposit_and_start(&podman, &units, dir.path(), Some(&inventory))
        .await
        .expect("only a broken boundary aborts");

    assert!(matches!(
        outcome.first_failure,
        Some(ServiceError::UnitFailed { name, detail })
            if name == "fadogen.network" && detail.contains("read-only")
    ));
    assert!(!outcome.failed_files.contains("standalone.container"));
    // The skipped Unit was still driven.
    assert_eq!(
        podman.calls().last(),
        Some(&PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "start",
            "standalone.service"
        ]))
    );
}

#[tokio::test]
async fn a_container_whose_deposit_failed_is_not_started() {
    let dir = tempfile::tempdir().unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(failed_output("disk full")) // batched deposit fails
        .ssh_output(ok_output("")); // daemon-reload, then no start

    let outcome = deposit_and_start(&podman, &test_units(), dir.path(), None)
        .await
        .expect("only a broken boundary aborts");

    assert!(matches!(
        outcome.first_failure,
        Some(ServiceError::UnitFailed { name, .. })
            if name == "fadogen.network, standalone.container"
    ));
    assert_eq!(
        podman.calls().last(),
        Some(&PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"]))
    );
}

#[tokio::test]
async fn a_broken_boundary_surfaces_as_machine_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let podman =
        ScriptedPodman::new().ssh_result(Err(command_failed("machine ssh", "not running")));

    let err = deposit_and_start(&podman, &test_units(), dir.path(), None)
        .await
        .expect_err("boundary failure surfaces");

    assert!(matches!(err, ServiceError::MachineUnavailable(d) if d.contains("not running")));
}
