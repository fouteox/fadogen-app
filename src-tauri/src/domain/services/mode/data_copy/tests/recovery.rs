use super::*;

#[tokio::test]
async fn a_postgresql_copy_runs_every_client_in_the_member() {
    // The same frame as MariaDB, with the clients PostgreSQL ships: the
    // target is dumped first, then emptied and reloaded from the
    // source, which is only ever read (ADR 0025). The member answers on
    // its own socket, where the trust rule of its HBA file stands, and
    // the native instance is joined through the host gateway.
    let dir = tempfile::tempdir().unwrap();
    let podman = member_running()
        .ssh_output(output(0, "")) // the source carries no superuser extension
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(0, ""));

    copy_database(
        &podman,
        &DataCopy {
            direction: CopyDirection::ToContainer,
            member: postgres_member(),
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
    let (_, backup) = replayed(&script(&calls[0])).await;
    let dumped = named(backup, "pg_dump");
    assert_eq!(dumped.len(), 1, "{dumped:?}");
    assert!(dumped[0].contains("--no-owner --no-privileges"));
    assert!(
        dumped[0].ends_with(" -p 5432 -U _fadogen_admin"),
        "the target is the member, reached on its own socket: {dumped:?}"
    );
    let (_, load) = replayed(&script(&calls[1])).await;
    let read = named(load.clone(), "pg_dump");
    assert!(
        read[0].ends_with(" -h host.containers.internal -p 5432 -U root"),
        "the source is the native instance, joined through the gateway: {read:?}"
    );
    let loaded = named(load, "psql");
    assert!(
        loaded
            .iter()
            .any(|call| call.contains("--single-transaction -p 5432 -U _fadogen_admin")),
        "a load that breaks halfway leaves the target empty, not half full: {loaded:?}"
    );
    let left: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(
        left[0].starts_with("replaced."),
        "what the copy replaced is kept, and no longer says a copy is due: {left:?}"
    );
}

#[tokio::test]
async fn a_copy_that_fails_reloads_the_target_from_its_backup() {
    // The gesture never leaves a half-loaded target behind: the backup
    // taken first is fed back in, and the copy's own failure is what
    // surfaces (ADR 0025).
    let dir = tempfile::tempdir().unwrap();
    let podman = member_running()
        .ssh_output(output(0, "1\n")) // the native instance holds the database
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(21, ""))
        .ssh_output(output(0, ""));

    let failure = copy_database(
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
    .expect_err("the copy fails");
    assert!(
        failure.to_string().contains("copied"),
        "the copy's own failure surfaces, not the restore's success: {failure}"
    );

    // The read of the member and the probe of the source come first,
    // the phases follow them.
    let calls = &podman.calls()[2..];
    assert_eq!(calls.len(), 3);
    let restore = script(&calls[2]);
    assert!(
        restore.contains("H4sIAAAAAAAAA+3BMQ=="),
        "the backup goes back in"
    );
    assert!(restore.contains("--protocol=socket"), "into the target");
    // The backup outlives the failed gesture: the developer retries, or
    // switches without a copy, and the file is what the next gesture
    // overwrites.
    assert!(
        dir.path()
            .join("fadogen-app-ab123456-mariadb11-data.to-container.sql.gz")
            .is_file()
    );
}

#[tokio::test]
async fn a_restore_that_fails_too_surfaces_over_the_copy() {
    // The target is then neither the source's data nor its own: that is
    // the failure the developer has to see.
    let dir = tempfile::tempdir().unwrap();
    let podman = member_running()
        .ssh_output(output(0, "1\n")) // the native instance holds the database
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(21, ""))
        .ssh_output(output(1, ""));

    let failure = copy_database(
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
    .expect_err("the copy fails");
    assert!(failure.to_string().contains("backup"), "{failure}");
}

#[tokio::test]
async fn a_backup_left_by_a_failed_copy_is_what_makes_the_retry_copy_again() {
    // The gesture that failed left the project in the Container mode,
    // so its mode no longer says a copy is due: the backup it could not
    // consume does, and only for the direction that took it (ADR 0025).
    let dir = tempfile::tempdir().unwrap();
    let copy = DataCopy {
        direction: CopyDirection::ToContainer,
        member: member(),
        gateway: "host.containers.internal",
        backup_dir: dir.path(),
        member_start_timeout: MEMBER_START_TIMEOUT,
        spares_a_filled_target: false,
        project_id: "ab123456",
    };
    assert!(!copy.member_copy().is_due());

    let podman = member_running()
        .ssh_output(output(0, "1\n")) // the native instance holds the database
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(21, ""))
        .ssh_output(output(0, ""));
    copy_database(&podman, &copy, &silent_emitter())
        .await
        .expect_err("the copy fails");
    assert!(copy.member_copy().is_due(), "the retry must copy again");

    // The other direction's own failure never triggers the way in: a
    // refused return would otherwise overwrite the member at the next
    // redeposit.
    let back = DataCopy {
        direction: CopyDirection::ToNative,
        ..copy
    };
    assert!(!back.member_copy().is_due() || backup_path(&back) != backup_path(&copy));

    let podman = member_running()
        .ssh_output(output(0, "1\n")) // the native instance holds the database
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(0, ""));
    copy_database(&podman, &copy, &silent_emitter())
        .await
        .expect("the retry succeeds");
    assert!(
        !copy.member_copy().is_due(),
        "a landed copy is no longer due"
    );
}
