use super::*;

#[tokio::test(start_paused = true)]
async fn a_copy_into_the_container_waits_for_a_member_still_activating() {
    // Nobody has read the member when the receipt of its identity is
    // current: the gesture started the pod's service alone, and an
    // `exec` in a member that does not run yet fails the save in well
    // under a second (issue #204).
    let dir = tempfile::tempdir().unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(output(3, "activating\n"))
        .ssh_output(output(0, "active\n"))
        .ssh_output(output(0, "1\n")) // the native instance holds the database
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(0, ""));

    copy_database(&podman, &into_the_container(dir.path()), &silent_emitter())
        .await
        .expect("the copy waits, then passes");

    let calls = podman.calls();
    assert_eq!(calls.len(), 5);
    for read in &calls[..2] {
        assert_eq!(
            read,
            &PodmanCall::ssh(&["systemctl", "--user", "is-active", "fadogen-app-db.service"])
        );
    }
    assert!(script(&calls[3]).contains("mariadb-dump"));
}

#[tokio::test(start_paused = true)]
async fn a_copy_into_the_container_never_runs_in_a_member_that_did_not_settle_active() {
    let dir = tempfile::tempdir().unwrap();
    for (answers, detail) in [
        (
            vec![output(3, "activating\n"), output(3, "failed\n")],
            "the member failed to start",
        ),
        (vec![output(3, "inactive\n")], "the member is not running"),
        (
            vec![output(3, "activating\n"); 90 * 4 + 1],
            "the member was still activating after 90 s",
        ),
        (
            vec![output(3, "deactivating\n")],
            "the member's activity is indeterminate",
        ),
    ] {
        let mut podman = ScriptedPodman::new();
        let reads = answers.len();
        for answer in answers {
            podman = podman.ssh_output(answer);
        }
        let failure = copy_database(&podman, &into_the_container(dir.path()), &silent_emitter())
            .await
            .expect_err("no phase runs");
        let ServiceError::DataCopyFailed { detail: said, .. } = failure else {
            panic!("{failure}");
        };
        assert_eq!(said, detail);
        assert_eq!(podman.calls().len(), reads, "no exec followed the reads");
    }
}

#[tokio::test]
async fn a_copy_into_the_container_built_without_a_bound_is_refused() {
    // Nothing scripted: a read or a phase would panic on its first call.
    let dir = tempfile::tempdir().unwrap();
    let podman = ScriptedPodman::new();
    let copy = DataCopy {
        member_start_timeout: None,
        ..into_the_container(dir.path())
    };
    let failure = copy_database(&podman, &copy, &silent_emitter())
        .await
        .expect_err("the copy is refused");
    assert!(failure.to_string().contains("no bound"), "{failure}");
    assert!(podman.calls().is_empty());
}

#[tokio::test]
async fn a_copy_into_the_container_saves_the_member_before_loading_the_native_data() {
    // The target is dumped under the app's data directory first, then
    // emptied and reloaded from the source, which is only ever read
    // (ADR 0025). A successful copy keeps no backup: the data it
    // replaced still lives on the source side.
    let dir = tempfile::tempdir().unwrap();
    let podman = member_running()
        .ssh_output(output(0, "1\n")) // the native instance holds the database
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(0, ""));

    copy_database(
        &podman,
        &DataCopy {
            direction: CopyDirection::ToContainer,
            member: member(),
            gateway: "host.containers.internal",
            backup_dir: dir.path(),
            member_start_timeout: MEMBER_START_TIMEOUT,
            spares_a_filled_target: false,
            project_id: "ab123456",
        },
        &silent_emitter(),
    )
    .await
    .expect("the copy succeeds");

    // The read of the member and the probe of the source come first,
    // the phases follow them.
    let calls = &podman.calls()[2..];
    assert_eq!(calls.len(), 2);
    // The backup reads the target, the member, over its own socket,
    // the only way its root account is reachable.
    let (_, backup) = replayed(&script(&calls[0])).await;
    let dumped = named(backup, "mariadb-dump");
    assert_eq!(dumped.len(), 1, "{dumped:?}");
    assert!(dumped[0].starts_with("MYSQL_PWD=admin-secret mariadb-dump --protocol=socket"));
    assert!(!dumped[0].contains("host.containers.internal"));
    // The load empties the target and reads the source through the host
    // gateway, both clients running inside the member.
    let (handed, load) = replayed(&script(&calls[1])).await;
    assert_eq!(
        handed.matches("DROP DATABASE IF EXISTS `app`").count(),
        1,
        "the source side is only ever read: {handed}"
    );
    let read = named(load, "mariadb-dump");
    assert!(
        read[0].starts_with("mariadb-dump --protocol=tcp -h host.containers.internal -P3306"),
        "{read:?}"
    );
    assert!(
        std::fs::read_dir(dir.path()).unwrap().all(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("replaced.")),
        "a copy that landed is no longer due"
    );
}
