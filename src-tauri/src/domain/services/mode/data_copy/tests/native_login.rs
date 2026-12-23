use super::*;

fn back_to_native<'a>(dir: &'a Path, member: DatabaseMember<'a>) -> DataCopy<'a> {
    DataCopy {
        direction: CopyDirection::ToNative,
        member,
        ..into_the_container(dir)
    }
}

#[tokio::test]
async fn the_way_back_gives_the_login_of_the_env_its_database() {
    // The native instances only hold their superuser. A project whose
    // `.env` names another login would find its data there and no way in
    // (issue #762).
    let dir = tempfile::tempdir().unwrap();
    for engine in [DatabaseEngine::MariaDb, DatabaseEngine::MySql] {
        let copy = back_to_native(dir.path(), member_of(engine));
        let handed = handed_to_the_target(&copy, Phase::Load).await;
        let created = handed
            .find("CREATE USER ''app''@''127.0.0.1'' IDENTIFIED BY ''secret''")
            .expect("the login is created with its own password");
        assert!(
            handed.contains("GRANT ALL PRIVILEGES ON `app`.* TO "),
            "{engine:?}: {handed}"
        );
        assert!(
            created < handed.find("DROP DATABASE").unwrap(),
            "a login the instance refuses leaves the target untouched: {handed}"
        );
    }
    let copy = back_to_native(dir.path(), postgres_member());
    let handed = handed_to_the_target(&copy, Phase::Load).await;
    let created = handed
        .find("SELECT format('CREATE ROLE %I LOGIN', 'app') WHERE NOT EXISTS")
        .expect("the login is created when it is missing");
    assert!(created < handed.find("DROP DATABASE").unwrap(), "{handed}");
}

#[tokio::test]
async fn no_login_is_written_where_none_is_missing() {
    // The pod's logins belong to the identity reconciliation, and the
    // superuser is on every native instance already.
    let dir = tempfile::tempdir().unwrap();
    for engine in [
        DatabaseEngine::MariaDb,
        DatabaseEngine::MySql,
        DatabaseEngine::PostgreSql,
    ] {
        let into = DataCopy {
            member: member_of(engine),
            ..into_the_container(dir.path())
        };
        for phase in [Phase::Backup, Phase::Load, Phase::Restore] {
            let handed = handed_to_the_target(&into, phase).await;
            assert!(!handed.contains("CREATE USER"), "{engine:?}: {handed}");
            assert!(!handed.contains("CREATE ROLE"), "{engine:?}: {handed}");
        }
    }
    let superuser = DatabaseMember {
        username: "root",
        password: "",
        ..member()
    };
    let handed = handed_to_the_target(&back_to_native(dir.path(), superuser), Phase::Load).await;
    assert!(!handed.contains("CREATE USER"), "{handed}");
    assert!(!handed.contains("GRANT"), "{handed}");
}

#[tokio::test]
async fn the_grant_reaches_the_projects_database_alone() {
    // A database name in a grant is a pattern: unescaped, `my_app` would
    // open `my1app`, another project's database, to this login.
    let dir = tempfile::tempdir().unwrap();
    let copy = back_to_native(
        dir.path(),
        DatabaseMember {
            database: "my_app",
            ..member()
        },
    );
    let handed = handed_to_the_target(&copy, Phase::Load).await;
    assert!(handed.contains(r"ON `my\_app`.* TO "), "{handed}");
}

#[tokio::test]
async fn a_login_cannot_break_out_of_the_copy_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let witness = dir.path().join("broke-out");
    let hostile = format!("x'; touch {}; #", witness.display());
    for engine in [
        DatabaseEngine::MariaDb,
        DatabaseEngine::MySql,
        DatabaseEngine::PostgreSql,
    ] {
        let copy = back_to_native(
            dir.path(),
            DatabaseMember {
                username: &hostile,
                password: &hostile,
                ..member_of(engine)
            },
        );
        let handed = handed_to_the_target(&copy, Phase::Load).await;
        assert!(!witness.exists(), "{engine:?} ran the login: {handed}");
        assert!(
            handed.contains("x''"),
            "{engine:?} doubles its quote: {handed}"
        );
    }
}

#[tokio::test]
async fn a_role_holding_a_blank_reaches_the_server_whole() {
    // The server splits `PGOPTIONS` on blanks: a bare one would cut the
    // role short and hand its rest over as options.
    let dir = tempfile::tempdir().unwrap();
    let copy = back_to_native(
        dir.path(),
        DatabaseMember {
            username: "my login",
            ..postgres_member()
        },
    );
    let (_, _, loads) = run_phase_with_calls(&copy, Phase::Load).await;
    assert!(
        loads
            .iter()
            .any(|call| call.starts_with(r"PGOPTIONS=-c role=my\ login PGDATABASE=app")),
        "{loads:?}"
    );
}

#[tokio::test]
async fn a_backup_the_login_cannot_load_goes_back_in_under_the_superuser() {
    // The backup is the last copy of what the native instance held. The
    // login takes it back when it can, so a failed return never costs the
    // project its access, and the superuser takes what the login is refused.
    let dir = tempfile::tempdir().unwrap();
    let copy = back_to_native(dir.path(), postgres_member());
    let restore = engine_script(&copy, Phase::Restore, Some(EMPTY_BACKUP)).unwrap();
    let restore = String::from_utf8(restore.render()).unwrap();
    for (refusal, expected) in [
        ("", vec!["role=app"]),
        (
            "case $PGOPTIONS in *role=app) exit 3 ;; esac",
            vec!["role=app", "role=root"],
        ),
    ] {
        let clients = FakeClients::new();
        let log = dir.path().join(format!("roles-{}", expected.len()));
        clients.replace(
            "psql",
            &format!(
                "case $PGOPTIONS in *role=*) echo \"${{PGOPTIONS#-c }}\" >> \"{}\" ;; esac\ncat \
                 >/dev/null\n{refusal}\nexit 0",
                log.display()
            ),
        );
        let output = clients.run(&restore).await;
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            std::fs::read_to_string(&log)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            expected
        );
    }
}
