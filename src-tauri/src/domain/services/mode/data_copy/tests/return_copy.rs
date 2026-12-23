use super::*;

#[tokio::test]
async fn the_copy_back_runs_a_stopped_member_and_leaves_it_as_it_found_it() {
    // A project whose pod is switched off still carries its data out of
    // it: the member runs for the length of the copy and no longer, so
    // a refused switch leaves the pod exactly as it was (ADR 0025).
    let dir = tempfile::tempdir().unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(output(3, "inactive\n"))
        .ssh_output(output(0, ""))
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(0, ""))
        .ssh_output(output(0, ""));

    copy_database(
        &podman,
        &DataCopy {
            direction: CopyDirection::ToNative,
            member: member(),
            gateway: "host.containers.internal",
            backup_dir: dir.path(),
            member_start_timeout: None,
            spares_a_filled_target: false,
            project_id: "ab123456",
        },
        &silent_emitter(),
    )
    .await
    .expect("the copy succeeds");

    let calls = podman.calls();
    assert_eq!(calls.len(), 5);
    assert_eq!(
        calls[0],
        PodmanCall::ssh(&["systemctl", "--user", "is-active", "fadogen-app-db.service"])
    );
    assert_eq!(
        calls[1],
        PodmanCall::ssh(&["systemctl", "--user", "start", "fadogen-app-db.service"])
    );
    // The backup reads the target, which on the way back is the native
    // instance, through the host gateway.
    let (_, backup) = replayed(&script(&calls[2])).await;
    assert!(
        named(backup, "mariadb-dump")[0].contains("-h host.containers.internal"),
        "the backup reads the native instance"
    );
    let (_, load) = replayed(&script(&calls[3])).await;
    assert!(
        named(load, "mariadb-dump")[0].contains("--protocol=socket"),
        "the load reads the member over its own socket"
    );
    assert_eq!(
        calls[4],
        PodmanCall::ssh(&["systemctl", "--user", "stop", "fadogen-app-db.service"])
    );
}

#[tokio::test]
async fn the_copy_back_leaves_a_running_member_running() {
    // The member was already up: the gesture that follows is what stops
    // it, and stopping it here would take the project's pod down under
    // a switch that may yet be refused.
    let dir = tempfile::tempdir().unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(output(0, "active\n"))
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(0, ""));

    copy_database(
        &podman,
        &DataCopy {
            direction: CopyDirection::ToNative,
            member: member(),
            gateway: "host.containers.internal",
            backup_dir: dir.path(),
            member_start_timeout: None,
            spares_a_filled_target: false,
            project_id: "ab123456",
        },
        &silent_emitter(),
    )
    .await
    .expect("the copy succeeds");

    assert_eq!(podman.calls().len(), 3);
}

#[tokio::test]
async fn the_copy_back_starts_a_member_still_activating_and_so_waits_for_it() {
    // The way back carries no window of its own: whatever is not
    // `active` goes through `start`, which blocks until the member
    // runs, the job of a member already starting included.
    let dir = tempfile::tempdir().unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(output(3, "activating\n"))
        .ssh_output(output(0, ""))
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(0, ""))
        .ssh_output(output(0, ""));

    copy_database(
        &podman,
        &DataCopy {
            direction: CopyDirection::ToNative,
            member: member(),
            gateway: "host.containers.internal",
            backup_dir: dir.path(),
            member_start_timeout: None,
            spares_a_filled_target: false,
            project_id: "ab123456",
        },
        &silent_emitter(),
    )
    .await
    .expect("the copy succeeds");

    let calls = podman.calls();
    assert_eq!(
        calls[1],
        PodmanCall::ssh(&["systemctl", "--user", "start", "fadogen-app-db.service"]),
        "the blocking start precedes every phase"
    );
    let (_, backup) = replayed(&script(&calls[2])).await;
    assert!(named(backup, "mariadb-dump")[0].contains("-h host.containers.internal"));
}
