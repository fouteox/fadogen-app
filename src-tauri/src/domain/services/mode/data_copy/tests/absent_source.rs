use super::*;

/// The preflight of one engine's copy into the container, as rendered.
fn probe(copy: &DataCopy<'_>) -> String {
    let preflight = preflight(copy)
        .unwrap()
        .expect("the way in has a preflight");
    String::from_utf8(preflight.script.render()).unwrap()
}

#[tokio::test]
async fn a_native_instance_without_the_database_leaves_nothing_to_copy() {
    // The instance is shared by every project, so it may answer and never
    // have held this one's database: the member keeps what it has, no
    // backup is taken and no phase is announced (issue #761).
    let dir = tempfile::tempdir().unwrap();
    for engine in [
        DatabaseEngine::MariaDb,
        DatabaseEngine::MySql,
        DatabaseEngine::PostgreSql,
    ] {
        let podman = member_running().ssh_output(output(SOURCE_ABSENT, ""));
        let (emitter, events) = recording_emitter();
        let copy = DataCopy {
            member: member_of(engine),
            ..into_the_container(dir.path())
        };

        let crossing = copy_database(&podman, &copy, &emitter)
            .await
            .unwrap_or_else(|e| panic!("{engine:?}: {e}"));

        assert_eq!(crossing, Crossing::NothingToCopy, "{engine:?}");
        assert_eq!(podman.calls().len(), 2, "{engine:?}: no phase ran");
        assert!(events.lock().unwrap().is_empty(), "{engine:?}");
        assert!(!copy.member_copy().is_due(), "{engine:?}");
    }
}

#[tokio::test]
async fn a_backup_still_standing_is_never_settled_by_a_source_without_the_database() {
    // The backup is what a failed copy left of the member, and nothing on
    // the native side can replace it any more: the gesture says where it is.
    let dir = tempfile::tempdir().unwrap();
    let copy = into_the_container(dir.path());
    let backup = backup_path(&copy);
    std::fs::write(&backup, b"saved").unwrap();
    let podman = member_running().ssh_output(output(SOURCE_ABSENT, ""));

    let failure = copy_database(&podman, &copy, &silent_emitter())
        .await
        .expect_err("the copy is refused");

    assert!(
        failure.to_string().contains(&backup.display().to_string()),
        "{failure}"
    );
    assert_eq!(std::fs::read(&backup).unwrap(), b"saved");
}

#[tokio::test]
async fn each_engine_reads_the_absence_from_an_answer_and_never_from_a_failure() {
    // Run by a real shell: a client that prints nothing says the database
    // is not there, and one that fails ends the probe on its own code.
    let dir = tempfile::tempdir().unwrap();
    for (engine, client) in [
        (DatabaseEngine::MariaDb, "mariadb"),
        (DatabaseEngine::MySql, "mysql"),
        (DatabaseEngine::PostgreSql, "psql"),
    ] {
        let copy = DataCopy {
            member: member_of(engine),
            ..into_the_container(dir.path())
        };
        let probe = probe(&copy);
        for (answer, code) in [
            ("echo 1", 0),
            ("cat >/dev/null", SOURCE_ABSENT),
            ("cat >/dev/null; exit 2", 2),
        ] {
            let clients = FakeClients::new();
            clients.replace(client, answer);
            let output = clients.run(&probe).await;
            assert_eq!(
                output.status.code(),
                Some(code),
                "{engine:?} answering `{answer}`: {output:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_database_name_stays_a_value_in_the_probe_of_every_engine() {
    let dir = tempfile::tempdir().unwrap();
    let witness = dir.path().join("broke-out");
    let hostile = format!("x'; touch {}; #", witness.display());
    for (engine, client) in [
        (DatabaseEngine::MariaDb, "mariadb"),
        (DatabaseEngine::MySql, "mysql"),
        (DatabaseEngine::PostgreSql, "psql"),
    ] {
        let copy = DataCopy {
            member: DatabaseMember {
                database: &hostile,
                ..member_of(engine)
            },
            ..into_the_container(dir.path())
        };
        let handed = dir.path().join(format!("handed-{engine:?}"));
        let clients = FakeClients::new();
        clients.replace(client, &format!("cat >> \"{}\"\necho 1", handed.display()));
        let output = clients.run(&probe(&copy)).await;
        assert!(output.status.success(), "{engine:?}: {output:?}");
        assert!(!witness.exists(), "{engine:?}: the name ran as a command");
        let handed = std::fs::read_to_string(&handed).unwrap();
        assert!(
            handed.contains(&format!("= {};", database::literal(&hostile))),
            "{engine:?}: the client reads the name as a literal: {handed}"
        );
    }
}

#[test]
fn the_way_back_to_native_has_no_preflight() {
    // The member always holds the project's database: the reconciliation of
    // its identity created it.
    let dir = tempfile::tempdir().unwrap();
    for engine in [
        DatabaseEngine::MariaDb,
        DatabaseEngine::MySql,
        DatabaseEngine::PostgreSql,
    ] {
        let copy = DataCopy {
            direction: CopyDirection::ToNative,
            member: member_of(engine),
            member_start_timeout: None,
            ..into_the_container(dir.path())
        };
        assert!(preflight(&copy).unwrap().is_none(), "{engine:?}");
    }
}
