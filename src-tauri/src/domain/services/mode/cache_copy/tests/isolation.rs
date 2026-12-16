use super::*;
#[tokio::test]
async fn the_way_in_keeps_the_project_and_drops_every_other_key() {
    // The script is run by a real shell against servers that only
    // answer: the member replicates, comes back to a master, and
    // unlinks the keys of every other project the synchronization
    // brought over, in every logical database, since the project's
    // own live in two of them.
    let dir = tempfile::tempdir().unwrap();
    let prefixes = prefixes();
    let calls = calls_of(
        &copy(CopyDirection::ToContainer, &prefixes, dir.path()),
        Phase::Load,
        KEYS,
    )
    .await;
    assert!(
        calls
            .iter()
            .any(|call| call.contains("REPLICAOF host.containers.internal 6379")),
        "{calls:?}"
    );
    assert!(calls.iter().any(|call| call.contains("REPLICAOF NO ONE")));
    let unlinked: Vec<&String> = calls
        .iter()
        .filter(|call| call.contains("UNLINK"))
        .collect();
    assert_eq!(unlinked.len(), 2, "one batch per database: {calls:?}");
    assert!(unlinked[0].ends_with("-n 0 UNLINK other-database-cache-home"));
    assert!(unlinked[1].ends_with("-n 1 UNLINK other-database-cache-home"));
    assert!(
        !calls
            .iter()
            .any(|call| call.contains("UNLINK app") || call.contains("FLUSHDB")),
        "nothing of the project's is dropped, in any database: {calls:?}"
    );
}

#[tokio::test]
async fn the_way_back_migrates_the_project_and_leaves_the_rest_standing() {
    // The target is emptied of the project's own keys, one prefix and
    // one database at a time, and those keys are migrated back into the
    // same database they came from: a key belonging to another project
    // is neither dropped nor carried.
    let dir = tempfile::tempdir().unwrap();
    let prefixes = prefixes();
    let calls = calls_of(
        &copy(CopyDirection::ToNative, &prefixes, dir.path()),
        Phase::Load,
        KEYS,
    )
    .await;
    assert!(
        !calls.iter().any(|call| call.contains("REPLICAOF")),
        "a shared instance is never made a replica: {calls:?}"
    );
    let unlinked: Vec<&String> = calls
        .iter()
        .filter(|call| call.contains("UNLINK"))
        .collect();
    assert_eq!(unlinked.len(), 3, "one batch per prefix that held keys");
    assert!(unlinked[0].ends_with("-n 0 UNLINK app-database-queues:default"));
    assert!(unlinked[1].ends_with("-n 0 UNLINK app_horizon:masters"));
    assert!(unlinked[2].ends_with("-n 1 UNLINK app-database-laravel-cache-home"));
    let migrated: Vec<&String> = calls
        .iter()
        .filter(|call| call.contains("MIGRATE"))
        .collect();
    assert_eq!(migrated.len(), 3, "{calls:?}");
    assert!(migrated[0].contains("MIGRATE host.containers.internal 6379  0 5000"));
    assert!(migrated[0].ends_with("COPY REPLACE KEYS app-database-queues:default"));
    assert!(
        migrated[2].contains("MIGRATE host.containers.internal 6379  1 5000")
            && migrated[2].ends_with("COPY REPLACE KEYS app-database-laravel-cache-home"),
        "the cache database crosses into the same one it came from: {migrated:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|call| call.contains("other-database-cache-home")),
        "another project's key is never named: {calls:?}"
    );
}

#[tokio::test]
async fn a_backup_saves_the_project_alone_and_a_restore_puts_it_back() {
    // The reserve replicates the target, keeps the project's keys and
    // saves; the restore starts one back from that file and migrates
    // it into the target, which the way in empties first.
    let dir = tempfile::tempdir().unwrap();
    let prefixes = prefixes();
    let saved = calls_of(
        &copy(CopyDirection::ToNative, &prefixes, dir.path()),
        Phase::Backup,
        KEYS,
    )
    .await;
    assert!(
        saved
            .iter()
            .any(|call| call.contains("REPLICAOF host.containers.internal 6379"))
    );
    assert!(saved.iter().any(|call| call.contains("SAVE")));
    assert!(saved.iter().any(|call| call.contains("SHUTDOWN NOSAVE")));
    let unlinked: Vec<&String> = saved
        .iter()
        .filter(|call| call.contains("UNLINK"))
        .collect();
    assert_eq!(unlinked.len(), 2, "{saved:?}");
    assert!(unlinked[0].ends_with("-n 0 UNLINK other-database-cache-home"));
    assert!(unlinked[1].ends_with("-n 1 UNLINK other-database-cache-home"));

    let restored = calls_of(
        &copy(CopyDirection::ToContainer, &prefixes, dir.path()),
        Phase::Restore,
        KEYS,
    )
    .await;
    assert!(restored.iter().any(|call| call.contains("FLUSHALL")));
    assert_eq!(
        restored
            .iter()
            .filter(|call| call.contains("MIGRATE 127.0.0.1 6379"))
            .count(),
        3,
        "{restored:?}"
    );
}
