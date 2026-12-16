use super::*;
#[tokio::test]
async fn a_copy_into_the_pod_replicates_the_native_instance_then_prunes() {
    // The member takes the native instance whole through the host
    // gateway, waits for the full synchronization, becomes a master
    // again, and drops every key that is not the project's (ADR 0025).
    let dir = tempfile::tempdir().unwrap();
    let prefixes = prefixes();
    let calls = calls_of(
        &copy(CopyDirection::ToContainer, &prefixes, dir.path()),
        Phase::Load,
        KEYS,
    )
    .await;
    let position = |needle: &str| {
        calls
            .iter()
            .position(|call| call.contains(needle))
            .unwrap_or_else(|| panic!("no {needle}: {calls:?}"))
    };
    let replicated = position("REPLICAOF host.containers.internal 6379");
    let synchronized = position("INFO replication");
    let released = position("REPLICAOF NO ONE");
    let scanned = position("--scan");
    let pruned = position("UNLINK");
    assert!(replicated < synchronized && synchronized < released);
    assert!(released < scanned && scanned < pruned, "{calls:?}");
    assert!(
        !calls.iter().any(|call| call.contains("--pattern")),
        "the prune walks every key, and keeps the project's: {calls:?}"
    );
    assert!(
        !calls.iter().any(|call| call.contains("MIGRATE")),
        "a full synchronization is what carries the keys this way"
    );
}

#[tokio::test]
async fn a_copy_back_to_the_native_instance_migrates_the_project_prefixes() {
    // Nothing replicates an instance every project shares: the
    // project's own keys are dropped there and migrated back in, in
    // batches, TTLs carried by MIGRATE itself (ADR 0025).
    let dir = tempfile::tempdir().unwrap();
    let prefixes = prefixes();
    let copy = copy(CopyDirection::ToNative, &prefixes, dir.path());
    let calls = calls_of(&copy, Phase::Load, KEYS).await;
    assert!(calls.iter().any(|call| call.contains(
            "MIGRATE host.containers.internal 6379  0 5000 COPY REPLACE KEYS app-database-queues:default"
        )));
    for pattern in ["app-database-*", "app_horizon:*"] {
        assert!(
            calls
                .iter()
                .any(|call| call.ends_with(&format!("--scan --pattern {pattern}"))),
            "{pattern}: {calls:?}"
        );
    }
    let script = text(&cache_script(&copy, Phase::Load, None).unwrap());
    assert_eq!(
        script_var(&script, "MIGRATE_BATCH").as_deref(),
        Some("1000"),
        "the copy travels in batches"
    );
    assert!(
        !calls.iter().any(|call| call.contains("REPLICAOF")),
        "a shared instance is never made a replica"
    );
    assert!(
        !calls
            .iter()
            .any(|call| call.contains("FLUSHALL") || call.contains("FLUSHDB")),
        "only the project's own keys are dropped there: {calls:?}"
    );
}

#[tokio::test]
async fn each_backup_carries_the_target_under_the_project_prefixes_alone() {
    // The backup is the RDB of a reserve server that replicated the
    // target and kept the project's keys alone: an instance two modes
    // share cannot be saved whole, and nothing else reads an RDB back.
    let dir = tempfile::tempdir().unwrap();
    let prefixes = prefixes();
    for (direction, replicated) in [
        (CopyDirection::ToContainer, "REPLICAOF 127.0.0.1 6379"),
        (
            CopyDirection::ToNative,
            "REPLICAOF host.containers.internal 6379",
        ),
    ] {
        let copy = copy(direction, &prefixes, dir.path());
        let calls = calls_of(&copy, Phase::Backup, KEYS).await;
        assert!(
            calls.iter().any(
                |call| call.starts_with("-s /tmp/fadogen-cache-reserve/reserve.sock")
                    && call.contains(replicated)
            ),
            "{direction:?} saves its own target: {calls:?}"
        );
        for command in ["UNLINK", "SAVE", "SHUTDOWN NOSAVE"] {
            assert!(
                calls.iter().any(|call| call.contains(command)),
                "{direction:?} {command}: {calls:?}"
            );
        }
        let script = text(&cache_script(&copy, Phase::Backup, None).unwrap());
        let channel = script.find("\nexec 3>&1 1>&2\n").expect("a backup channel");
        assert!(
            channel < script.find("\nwait_for target_ready").unwrap(),
            "standard output belongs to the backup alone: {script}"
        );
        assert!(script.contains("--port 0 --unixsocket"));
        assert!(
            script.contains("--logfile \"$RESERVE_DIR/reserve.log\""),
            "the reserve's own lines stay off the channel the backup travels on"
        );
        assert!(script.contains("gzip -c \"$RESERVE_DIR/$RESERVE_RDB\" | base64 >&3"));
    }
}

#[tokio::test]
async fn a_restore_puts_the_backup_back_under_the_project_prefixes() {
    // The reserve is started from the backup and migrated into the
    // target. The member's volume is the project's alone, so a load
    // that left the whole native instance in it is emptied first; the
    // native instance loses the project's keys and nothing else.
    let dir = tempfile::tempdir().unwrap();
    let prefixes = prefixes();
    let into_pod = copy(CopyDirection::ToContainer, &prefixes, dir.path());
    let script = text(&cache_script(&into_pod, Phase::Restore, Some(EMPTY_BACKUP)).unwrap());
    assert_eq!(script_var(&script, "BACKUP").as_deref(), Some(EMPTY_BACKUP));
    assert!(script.contains("| gzip -d > \"$RESERVE_DIR/$RESERVE_RDB\""));
    let calls = calls_of(&into_pod, Phase::Restore, KEYS).await;
    assert!(calls.iter().any(|call| call.contains("FLUSHALL")));
    assert!(
        calls
            .iter()
            .any(|call| call.contains("MIGRATE 127.0.0.1 6379"))
    );

    let to_native = calls_of(
        &copy(CopyDirection::ToNative, &prefixes, dir.path()),
        Phase::Restore,
        KEYS,
    )
    .await;
    assert!(!to_native.iter().any(|call| call.contains("FLUSHALL")));
    assert!(
        to_native
            .iter()
            .any(|call| call.ends_with("--scan --pattern app-database-*"))
    );
    assert!(
        to_native
            .iter()
            .any(|call| call.contains("MIGRATE host.containers.internal 6379"))
    );
}
