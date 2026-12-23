use super::*;

#[tokio::test]
async fn a_mysql_dump_leaves_the_source_servers_own_transaction_history_behind() {
    // MySQL runs with GTIDs on out of the box, and its dump replays the
    // source's `GTID_PURGED` on the target: two independent servers,
    // each with a history of its own, and the target refuses the
    // identifiers it has already executed. MariaDB writes none and its
    // dump does not know the option.
    let dir = tempfile::tempdir().unwrap();
    for member in [member(), mysql_member()] {
        let copy = DataCopy {
            direction: CopyDirection::ToContainer,
            member,
            gateway: "host.containers.internal",
            backup_dir: dir.path(),
            member_start_timeout: MEMBER_START_TIMEOUT,
            spares_a_filled_target: false,
            project_id: "ab123456",
        };
        let program = MysqlClient::Dump.binary(copy.member.engine);
        // The backup dumps the target, the load the source.
        for phase in [Phase::Backup, Phase::Load] {
            let dumps = calls_to(&copy, phase, program).await;
            assert_eq!(dumps.len(), 1, "{phase:?}: {dumps:?}");
            // Both separators are pinned: spliced without its own
            // space the flag would glue to the option before it, and
            // the dump would refuse the whole line.
            assert_eq!(
                dumps[0].ends_with(" --set-gtid-purged=OFF --databases app"),
                copy.member.engine == DatabaseEngine::MySql,
                "only mysqldump is told to leave them out: {dumps:?}"
            );
        }
    }
}

#[tokio::test]
async fn each_engine_of_the_mysql_family_is_addressed_by_its_own_binaries() {
    // MariaDB renamed all three of its clients and MySQL kept the
    // original names; neither image carries the other's, so every line
    // the copy writes is spelled for the engine its member runs, the
    // way the identity reconciliation already spells its own.
    let dir = tempfile::tempdir().unwrap();
    for (member, shell, dump, admin) in [
        (member(), "mariadb", "mariadb-dump", "mariadb-admin"),
        (mysql_member(), "mysql", "mysqldump", "mysqladmin"),
    ] {
        let copy = DataCopy {
            direction: CopyDirection::ToContainer,
            member,
            gateway: "host.containers.internal",
            backup_dir: dir.path(),
            member_start_timeout: MEMBER_START_TIMEOUT,
            spares_a_filled_target: false,
            project_id: "ab123456",
        };
        // The load reaches both sides: each is probed, the target is
        // handed its SQL and the source is read.
        let engine = copy.member.engine;
        let probes = calls_to(&copy, Phase::Load, admin).await;
        assert_eq!(probes.len(), 2, "{engine:?} probes both sides by {admin}");
        assert!(probes.iter().all(|call| call.ends_with(" ping")));
        assert!(
            !calls_to(&copy, Phase::Load, shell).await.is_empty(),
            "{engine:?} is handed its SQL by {shell}"
        );
        assert_eq!(
            calls_to(&copy, Phase::Load, dump).await.len(),
            1,
            "{engine:?} is read by {dump}"
        );
    }
}
