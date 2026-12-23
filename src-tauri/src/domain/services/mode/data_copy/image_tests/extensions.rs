use super::*;

#[tokio::test]
#[ignore = "requires an explicitly isolated Podman host; CI runs it"]
async fn a_postgresql_source_carrying_a_superuser_extension_is_refused_under_every_major() {
    assert_eq!(
        std::env::var("FADOGEN_DISPOSABLE_DATABASE_TESTS").as_deref(),
        Ok("1")
    );
    for major in catalog::database_majors(DatabaseEngine::PostgreSql) {
        a_postgresql_source_is_probed_for_superuser_extensions(major).await;
    }
}

/// The probe of issue #309 against one pinned major: a fresh database
/// names nothing, `plpgsql` included; `pg_stat_statements` refuses the
/// copy before the target is touched; `pgcrypto` and `citext`, trusted
/// extensions, cross under the owner role.
async fn a_postgresql_source_is_probed_for_superuser_extensions(major: &str) {
    let dir = tempfile::tempdir().unwrap();
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let slug = format!("probe{}", &suffix[..8]);
    let engine = DatabaseEngine::PostgreSql;
    let port = 5432;
    let database = "app";
    let administrator_password =
        database::administrator_password(dir.path(), &slug, "test", engine, major).unwrap();
    let bench = start_bench(&slug, &suffix);
    let db = bench_database(engine, major, port, &administrator_password);
    start_member(&bench, &slug, &db).await;
    start_native(&bench, engine, major, port).await;
    let member_admin = Admin {
        container: &bench.member,
        engine,
        user: database::POSTGRES_ADMIN,
        password: &administrator_password,
        port,
    };
    let native_admin = Admin {
        container: &bench.native,
        engine,
        user: NATIVE_ADMINISTRATOR,
        password: "",
        port,
    };
    member_admin.wait_ready().await;
    native_admin.wait_ready().await;
    database::reconcile(&bench, &bench.member, &db)
        .await
        .unwrap_or_else(|e| panic!("{major}: the member's identity: {e}"));

    // The reconciliation created the member's database, and the native
    // instance holds none yet: there is nothing to copy (issue #761).
    let member = DatabaseMember {
        slug: &slug,
        volume_key: "test",
        engine,
        major,
        port,
        database,
        username: &db.username,
        password: &db.password,
        administrator_password: &administrator_password,
    };
    let backups = dir.path().join("data-backups");
    let into_container = DataCopy {
        direction: CopyDirection::ToContainer,
        member,
        gateway: &bench.native,
        backup_dir: &backups,
        member_start_timeout: MEMBER_START_TIMEOUT,
        spares_a_filled_target: false,
        project_id: "test",
    };
    let crossing = copy_database(&bench, &into_container, &silent_emitter())
        .await
        .unwrap_or_else(|e| panic!("{major}: an absent database is no failure: {e}"));
    assert_eq!(crossing, Crossing::NothingToCopy, "{major}");

    // The target already holds data of its own, which a refusal keeps, and
    // the native side gets a database.
    let created = native_admin
        .run(None, &format!("CREATE DATABASE \"{database}\";"))
        .await;
    assert!(created.success(), "{major}: {}", created.stderr);
    for (admin, table_sql) in [
        (
            &member_admin,
            "CREATE TABLE kept (id int PRIMARY KEY, label text);\nINSERT INTO kept VALUES (1, \
                 'pod');",
        ),
        (
            &native_admin,
            "CREATE TABLE durable (id int PRIMARY KEY, label text);\nINSERT INTO durable \
                 VALUES (1, 'native'), (2, 'data');",
        ),
    ] {
        let filled = admin.run(Some(database), table_sql).await;
        assert!(filled.success(), "{major}: {}", filled.stderr);
    }
    let kept = member_admin.fingerprint(database, "kept").await;

    // A fresh database carries `plpgsql` alone, which no superuser has
    // to create, and the preamble's command tags stay off the output.
    let fresh = exec_in(
        &bench.member,
        &postgres_extensions_probe(&into_container).unwrap(),
    )
    .await;
    assert!(fresh.success(), "{major}: the probe runs: {}", fresh.stderr);
    assert_eq!(fresh.stdout, "", "{major}: a fresh database names nothing");

    let installed = native_admin
        .run(
            Some(database),
            "CREATE EXTENSION pg_stat_statements;\nCREATE EXTENSION pgcrypto;",
        )
        .await;
    assert!(installed.success(), "{major}: {}", installed.stderr);
    let failure = copy_database(&bench, &into_container, &silent_emitter())
        .await
        .expect_err("the copy is refused");
    let ServiceError::UntrustedPostgresExtensions { name, extensions } = &failure else {
        panic!("{major}: {failure}");
    };
    assert_eq!(name, &slug);
    assert_eq!(
        extensions,
        &["pg_stat_statements"],
        "{major}: a trusted extension is not named"
    );
    assert_eq!(
        member_admin.fingerprint(database, "kept").await,
        kept,
        "{major}: the target keeps its tables"
    );
    assert!(!backups.exists(), "{major}: no backup was taken");

    // Once the extension is dropped, trusted ones cross with the data.
    let dropped = native_admin
        .run(
            Some(database),
            "DROP EXTENSION pg_stat_statements;\nCREATE EXTENSION citext;",
        )
        .await;
    assert!(dropped.success(), "{major}: {}", dropped.stderr);
    copy_database(&bench, &into_container, &silent_emitter())
        .await
        .unwrap_or_else(|e| panic!("{major}: the data crosses: {e}"));
    assert_eq!(
        member_admin.fingerprint(database, "durable").await,
        native_admin.fingerprint(database, "durable").await,
        "{major}: the member holds exactly what the native instance held"
    );
    let carried = member_admin
        .run(
            Some(database),
            "SELECT string_agg(extname, ' ' ORDER BY extname) FROM pg_extension;",
        )
        .await;
    assert_eq!(
        carried.stdout.trim(),
        "citext pgcrypto plpgsql",
        "{major}: {}",
        carried.stderr
    );

    // An installed extension whose files a package change removed has
    // no metadata to say it is safe: the copy is refused, unnamed.
    let created = native_admin
        .run(Some(database), "CREATE EXTENSION pg_trgm;")
        .await;
    assert!(created.success(), "{major}: {}", created.stderr);
    let mut removal = Script::new();
    removal.line("rm \"$(pg_config --sharedir)\"/extension/pg_trgm.control");
    let removed = exec_in(&bench.native, &removal).await;
    assert!(removed.success(), "{major}: {}", removed.stderr);
    let copied = member_admin.fingerprint(database, "durable").await;
    let failure = copy_database(&bench, &into_container, &silent_emitter())
        .await
        .expect_err("the copy is refused");
    let ServiceError::DataCopyFailed { detail, .. } = &failure else {
        panic!("{major}: {failure}");
    };
    assert!(
        detail.contains("cannot bring into the pod") && !detail.contains("pg_trgm"),
        "{major}: {detail}"
    );
    assert_eq!(
        member_admin.fingerprint(database, "durable").await,
        copied,
        "{major}: the target keeps what the last copy brought"
    );
}
