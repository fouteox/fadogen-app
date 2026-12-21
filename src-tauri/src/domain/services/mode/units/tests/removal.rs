use super::*;

#[tokio::test]
async fn remove_retired_units_stops_removes_then_reloads() {
    // A past release deposited Mailpit and left its reference copy: the
    // reconciliation takes both away, in the order ADR 0013 requires,
    // stop the service, then delete the file, then daemon-reload.
    let dir = tempfile::tempdir().unwrap();
    let reference_dir = dir.path().join("units");
    std::fs::create_dir_all(&reference_dir).unwrap();
    std::fs::write(reference_dir.join("mailpit.container"), "[Container]\n").unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // stop mailpit.service
        .ssh_output(ok_output("")) // rm the deposited file
        .ssh_output(ok_output("")); // daemon-reload

    // The answer says the ports a retired container held are free now:
    // the launch restarts the native services that were refused them.
    assert!(remove_retired_units(&podman, &reference_dir).await.unwrap());

    assert_eq!(
        podman.calls(),
        vec![
            PodmanCall::ssh(&["systemctl", "--user", "stop", "mailpit.service"]),
            PodmanCall::ssh(&["rm", "-f", &format!("{QUADLET_DIR}/'mailpit.container'")]),
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"]),
        ]
    );
    assert!(!reference_dir.join("mailpit.container").exists());
}

#[tokio::test]
async fn remove_retired_units_drives_nothing_on_a_machine_that_never_held_them() {
    // No reference copy, so nothing was ever deposited here: the
    // scripted double panics on any unscripted call, which is the
    // assertion, a Machine that never ran Mailpit gets no gesture,
    // launch after launch.
    let dir = tempfile::tempdir().unwrap();
    let reference_dir = dir.path().join("units");
    std::fs::create_dir_all(&reference_dir).unwrap();
    let podman = ScriptedPodman::new();

    assert!(!remove_retired_units(&podman, &reference_dir).await.unwrap());

    assert!(podman.calls().is_empty());
}

#[tokio::test]
async fn removal_stops_then_removes_the_files_then_reloads_in_strict_order() {
    let dir = tempfile::tempdir().unwrap();
    let units = project_units();
    for unit in &units {
        std::fs::write(dir.path().join(unit.file_name()), unit.render()).unwrap();
    }
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // stop
        .ssh_output(ok_output("")) // rm
        .ssh_output(ok_output("")); // daemon-reload

    remove_units(&podman, &units, dir.path()).await.unwrap();

    // Stop before rm before daemon-reload (validation #38: a file removed
    // before its service stopped leaves a running `not-found` service).
    assert_eq!(
        podman.calls(),
        vec![
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "web-php.service",
                "web-pod.service",
            ]),
            PodmanCall::ssh(&[
                "rm",
                "-f",
                &format!("{QUADLET_DIR}/'web.pod'"),
                &format!("{QUADLET_DIR}/'web-php.container'"),
            ]),
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"]),
        ]
    );
    // The reference copies are gone with the deposited files.
    for unit in &units {
        assert!(!dir.path().join(unit.file_name()).exists());
    }
}

#[tokio::test]
async fn removal_never_deletes_a_file_whose_service_did_not_stop() {
    let dir = tempfile::tempdir().unwrap();
    let units = project_units();
    for unit in &units {
        std::fs::write(dir.path().join(unit.file_name()), unit.render()).unwrap();
    }
    let podman = ScriptedPodman::new().ssh_output(failed_output("job canceled"));

    let err = remove_units(&podman, &units, dir.path())
        .await
        .expect_err("a failing stop aborts the removal");

    assert!(
        matches!(err, ServiceError::UnitFailed { detail, .. } if detail.contains("job canceled"))
    );
    // Only the stop was attempted: no rm, no daemon-reload.
    assert_eq!(podman.calls().len(), 1);
    // The reference copies stay in place with the deposited files.
    for unit in &units {
        assert!(dir.path().join(unit.file_name()).exists());
    }
}

#[tokio::test]
async fn removal_tolerates_services_systemd_does_not_know() {
    // A recreated Machine lost the deposited Quadlets: `systemctl stop`
    // answers "unit not loaded" with exit code 5, and the removal must
    // still remove the files instead of aborting forever.
    let dir = tempfile::tempdir().unwrap();
    let units = project_units();
    let podman = ScriptedPodman::new()
        .ssh_output(CommandOutput {
            code: Some(5),
            stdout: String::new(),
            stderr: "Unit web-pod.service not loaded.".into(),
        })
        .ssh_output(ok_output("")) // rm
        .ssh_output(ok_output("")); // daemon-reload

    remove_units(&podman, &units, dir.path()).await.unwrap();

    assert_eq!(podman.calls().len(), 3);
}

#[tokio::test]
async fn removal_and_stop_of_no_units_touch_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let podman = ScriptedPodman::new();

    remove_units(&podman, &[], dir.path()).await.unwrap();
    stop_units(&podman, &[]).await.unwrap();

    assert!(podman.calls().is_empty());
}

#[tokio::test]
async fn the_tolerant_stop_accepts_not_loaded_but_surfaces_real_failures() {
    // A recreated Machine knows none of the cold-booted service names:
    // exit 5 means nothing runs under them, exactly what the cleanup
    // wants, while a genuine failure still refuses.
    let podman = ScriptedPodman::new().ssh_output(CommandOutput {
        code: Some(5),
        stdout: String::new(),
        stderr: "Unit standalone.service not loaded.".into(),
    });
    stop_units_tolerant(&podman, &test_units()).await.unwrap();

    let podman = ScriptedPodman::new().ssh_output(failed_output("job canceled"));
    stop_units_tolerant(&podman, &test_units())
        .await
        .expect_err("a real stop failure surfaces");
}

#[tokio::test]
async fn a_stop_for_a_mode_gesture_stays_strict_about_not_loaded() {
    // Only removal tolerates "not loaded": when a gesture stops a pod,
    // every delivered service is expected to exist, so exit 5 surfaces.
    let podman = ScriptedPodman::new().ssh_output(CommandOutput {
        code: Some(5),
        stdout: String::new(),
        stderr: "Unit standalone.service not loaded.".into(),
    });

    let err = stop_units(&podman, &test_units())
        .await
        .expect_err("a strict stop surfaces exit 5");
    assert!(
        matches!(err, ServiceError::UnitFailed { detail, .. } if detail.contains("not loaded"))
    );
}

#[tokio::test]
async fn stop_stops_every_unit_in_reverse_dependency_order() {
    let mut units = test_units();
    units.extend(project_units());
    let podman = ScriptedPodman::new().ssh_output(ok_output(""));

    stop_units(&podman, &units).await.unwrap();

    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "stop",
            "web-php.service",
            "web-pod.service",
            "standalone.service",
            "fadogen-network.service",
        ])]
    );
}
