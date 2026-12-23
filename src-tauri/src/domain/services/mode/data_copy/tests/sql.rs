use super::*;

#[tokio::test]
async fn a_postgresql_copy_hands_each_side_the_rows_under_its_own_role() {
    // The two sides share no role: in the pod the objects belong to the
    // role every application login starts its sessions as, so the
    // project's own login can migrate what the copy brought in;
    // natively they belong to that login itself. The dump carries no
    // owner, and each side's load names its own.
    let dir = tempfile::tempdir().unwrap();
    for (direction, owner, restorer) in [
        (
            CopyDirection::ToContainer,
            "_fadogen_owner",
            "_fadogen_owner",
        ),
        // The native backup is the last copy of what the target held: it
        // goes back in under the superuser, which is refused nothing.
        (CopyDirection::ToNative, "app", "root"),
    ] {
        let copy = DataCopy {
            direction,
            member: postgres_member(),
            gateway: "host.containers.internal",
            backup_dir: dir.path(),
            member_start_timeout: MEMBER_START_TIMEOUT,
            project_id: "ab123456",
        };
        let loads = calls_to(&copy, Phase::Load, "psql").await;
        assert!(
            loads
                .iter()
                .any(|call| call
                    .starts_with(&format!("PGOPTIONS=-c role={owner} PGDATABASE=app psql"))),
            "{direction:?} loads under the target's own role: {loads:?}"
        );
        let dumps = calls_to(&copy, Phase::Load, "pg_dump").await;
        assert!(
            dumps
                .iter()
                .all(|call| call.contains("--no-owner --no-privileges")),
            "{direction:?} reads no owner it could not restore: {dumps:?}"
        );
        for (phase, owner) in [(Phase::Load, owner), (Phase::Restore, restorer)] {
            let handed = handed_to_the_target(&copy, phase).await;
            assert!(
                handed.contains("DROP DATABASE IF EXISTS %I WITH (FORCE)"),
                "{phase:?} empties a database the project may still hold open: {handed}"
            );
            assert!(
                handed.contains(&format!("CREATE DATABASE %I OWNER %I', 'app', '{owner}'")),
                "{phase:?} builds it again for {owner}: {handed}"
            );
        }
        // A target with no database yet is saved as an empty one rather
        // than refusing the switch, and nothing it holds is dropped.
        let saved = handed_to_the_target(&copy, Phase::Backup).await;
        assert!(saved.contains("WHERE NOT EXISTS"));
        assert!(!saved.contains("DROP DATABASE"));
    }
}

#[tokio::test]
async fn the_backup_phase_yields_nothing_but_the_backup() {
    // Standard output is the channel the backup travels on, and the
    // host decodes what comes back whole. Both families run an
    // administrative client before the dump, and one that answers
    // there, psql acknowledges every statement it is handed, glues
    // its words in front of the base64, shifts the padding off a
    // multiple of four, and the switch fails on a backup nothing can
    // read. The stubbed clients hand their whole payload back, which is
    // louder than either real one.
    let dir = tempfile::tempdir().unwrap();
    for engine in [
        DatabaseEngine::MariaDb,
        DatabaseEngine::MySql,
        DatabaseEngine::PostgreSql,
    ] {
        let copy = DataCopy {
            direction: CopyDirection::ToContainer,
            member: member_of(engine),
            gateway: "host.containers.internal",
            backup_dir: dir.path(),
            member_start_timeout: MEMBER_START_TIMEOUT,
            project_id: "ab123456",
        };
        let (saved, said) = run_phase(&copy, Phase::Backup).await;
        let bytes = decode_base64(&saved)
            .unwrap_or_else(|e| panic!("{engine:?} saved more than its backup: {e}\n{saved}"));
        assert!(
            bytes.starts_with(&[0x1f, 0x8b]),
            "{engine:?} saved the gzip stream the restore reads back: {bytes:?}"
        );
        // Nothing was silenced to get there: the client still says what
        // it was handed, on the channel that carries no data.
        assert!(
            said.contains("CREATE DATABASE"),
            "{engine:?} keeps its administrative client audible: {said}"
        );
    }
}

#[tokio::test]
async fn a_database_name_cannot_break_out_of_the_copy_scripts() {
    // The name comes from the project's `.env`, which the developer
    // does not always write themselves. The member reaches the shared
    // native instance as a passwordless superuser, so a name escaping
    // its quotes would reach every other project's data.
    let dir = tempfile::tempdir().unwrap();
    // A file is the witness, not a word on standard output: the client
    // legitimately prints the whole name back, escaped or not.
    let witness = dir.path().join("broke-out");
    let hostile = format!("x'; touch {}; #", witness.display());
    let hostile = hostile.as_str();
    // Each family renders that name its own way, and both are written
    // out here rather than read back off the code: the mysql family
    // quotes an identifier in backticks, PostgreSQL hands the server a
    // string literal, where a quote is doubled, for `format('%I', …)` to
    // turn into one.
    for (engine, addressed) in [
        (DatabaseEngine::MariaDb, "`x'; touch "),
        (DatabaseEngine::MySql, "`x'; touch "),
        (DatabaseEngine::PostgreSql, "'x''; touch "),
    ] {
        let mut member = member_of(engine);
        member.database = hostile;
        let copy = DataCopy {
            direction: CopyDirection::ToContainer,
            member,
            gateway: "host.containers.internal",
            backup_dir: dir.path(),
            member_start_timeout: MEMBER_START_TIMEOUT,
            project_id: "ab123456",
        };
        for phase in [Phase::Backup, Phase::Load, Phase::Restore] {
            // The clients are replaced by `cat`, so what the shell hands
            // a server is what comes back on standard output: anything
            // the name managed to execute would show up there too.
            let printed = handed_to_the_target(&copy, phase).await;
            assert!(
                !witness.exists(),
                "{engine:?} {phase:?} ran the name instead of quoting it: {printed}"
            );
            assert!(
                printed.contains(addressed) && printed.contains("broke-out; #"),
                "{engine:?} {phase:?} must still address the database it was given: {printed}"
            );
        }
    }
}
