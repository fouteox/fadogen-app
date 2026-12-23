use super::*;

const ENGINES: [(DatabaseEngine, &str); 3] = [
    (DatabaseEngine::MariaDb, "mariadb"),
    (DatabaseEngine::MySql, "mysql"),
    (DatabaseEngine::PostgreSql, "psql"),
];

/// The replay of a copy its member is still owed.
fn replayed_copy(dir: &Path, engine: DatabaseEngine) -> DataCopy<'_> {
    DataCopy {
        member: member_of(engine),
        spares_a_filled_target: true,
        ..into_the_container(dir)
    }
}

#[tokio::test]
async fn a_member_that_has_tables_holds_the_replay_of_its_copy() {
    // The pod has served since the copy that failed, and what it wrote is
    // nowhere else: nothing is saved, emptied nor loaded.
    let dir = tempfile::tempdir().unwrap();
    for (engine, _) in ENGINES {
        let podman = member_running().ssh_output(output(TARGET_FILLED, ""));
        let (emitter, events) = recording_emitter();

        let crossing = copy_database(&podman, &replayed_copy(dir.path(), engine), &emitter)
            .await
            .unwrap_or_else(|e| panic!("{engine:?}: {e}"));

        assert_eq!(crossing, Crossing::Held, "{engine:?}");
        assert_eq!(podman.calls().len(), 2, "{engine:?}: no phase ran");
        assert!(events.lock().unwrap().is_empty(), "{engine:?}");
    }
}

#[tokio::test]
async fn tables_that_cannot_be_counted_refuse_the_replay() {
    let dir = tempfile::tempdir().unwrap();
    let podman = member_running().ssh_output(output(TARGET_UNREAD, ""));

    let failure = copy_database(
        &podman,
        &replayed_copy(dir.path(), DatabaseEngine::MariaDb),
        &silent_emitter(),
    )
    .await
    .expect_err("nothing says what a copy would replace");

    assert!(failure.to_string().contains("counted"), "{failure}");
    assert_eq!(podman.calls().len(), 2, "no phase ran");
}

#[tokio::test]
async fn each_engine_counts_the_tables_of_the_member_once_the_source_has_the_database() {
    // Run by a real shell: the client answers the source first, then the
    // count, and what it answers there decides.
    let dir = tempfile::tempdir().unwrap();
    for (engine, client) in ENGINES {
        let preflight = preflight(&replayed_copy(dir.path(), engine))
            .unwrap()
            .expect("the way in has a preflight");
        let script = String::from_utf8(preflight.script.render()).unwrap();
        for (counted, code) in [
            ("echo 0", 0),
            ("echo 3", TARGET_FILLED),
            ("exit 1", TARGET_UNREAD),
        ] {
            let clients = FakeClients::new();
            clients.replace(
                client,
                &format!(
                    "sql=$(cat)\ncase \"$sql\" in *[cC][oO][uU][nN][tT]*) {counted};; *) echo 1;; esac"
                ),
            );
            let output = clients.run(&script).await;
            assert_eq!(
                output.status.code(),
                Some(code),
                "{engine:?} counting `{counted}`: {output:?}"
            );
        }
    }
}

#[test]
fn an_entry_never_asks_what_the_member_holds() {
    // The project's data follows it into its pod, whatever a previous stay
    // left there.
    let dir = tempfile::tempdir().unwrap();
    for (engine, _) in ENGINES {
        let copy = DataCopy {
            spares_a_filled_target: false,
            ..replayed_copy(dir.path(), engine)
        };
        let preflight = preflight(&copy).unwrap().unwrap();
        let script = String::from_utf8(preflight.script.render()).unwrap();
        assert!(!script.contains("target_tables"), "{engine:?}: {script}");
    }
}
