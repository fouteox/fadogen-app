use super::*;

#[tokio::test]
#[ignore = "requires an explicitly isolated Podman host; CI runs it"]
async fn a_postgresql_project_carries_its_data_across_both_switches() {
    assert_eq!(
        std::env::var("FADOGEN_DISPOSABLE_DATABASE_TESTS").as_deref(),
        Ok("1")
    );
    let dir = tempfile::tempdir().unwrap();
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let slug = format!("copy{}", &suffix[..8]);
    let engine = DatabaseEngine::PostgreSql;
    let major = catalog::highest_database_major(engine);
    let port = 5432;
    let database = "app";
    let administrator_password =
        database::administrator_password(dir.path(), &slug, "test", engine, major).unwrap();
    let bench = start_bench(&slug, &suffix);
    let db = bench_database(engine, major, port, &administrator_password);
    start_member(&bench, &slug, &db).await;
    start_native(&bench, engine, major, port).await;

    // The member runs under the reserved superuser the catalog
    // bootstraps it with; the stand-in under the passwordless one
    // `initdb -U root` leaves on the host.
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

    // The identity the project's `.env` names, created in the member
    // exactly as a switch into the Container mode creates it: the
    // owner role, the login that starts its sessions as that role, and
    // the HBA rules that let it in.
    database::reconcile(&bench, &bench.member, &db)
        .await
        .expect("the member's identity is reconciled");

    // The project's data, on the native side it is about to leave.
    assert!(
        native_admin
            .run(None, &format!("CREATE DATABASE \"{database}\";"))
            .await
            .success()
    );
    assert!(
        native_admin
            .run(
                Some(database),
                "CREATE TABLE durable (id int PRIMARY KEY, label text);\nINSERT INTO durable \
                     VALUES (1, 'native'), (2, 'data');",
            )
            .await
            .success()
    );
    let native_fingerprint = native_admin.fingerprint(database, "durable").await;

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
        // A replay, on a member that has no table yet.
        spares_a_filled_target: true,
        project_id: "test",
    };
    copy_database(&bench, &into_container, &silent_emitter())
        .await
        .expect("the data crosses into the member");
    assert_eq!(
        member_admin.fingerprint(database, "durable").await,
        native_fingerprint,
        "the member holds exactly what the native instance held"
    );
    assert!(
        !backups
            .join(backup_of(&slug, engine, major, "to-container"))
            .exists(),
        "the copy that landed is no longer due"
    );
    assert!(
        backups
            .join(format!(
                "replaced.{}",
                backup_of(&slug, engine, major, "to-container")
            ))
            .exists(),
        "what it replaced is kept"
    );

    // What the copy loaded belongs to the owner role, so the login the
    // `.env` names migrates it: a Laravel migration alters a table the
    // copy brought in and creates one of its own. Without the handover
    // those objects would belong to the administrator and the project
    // would be locked out of its own schema.
    let mut application = Script::new();
    application
        .var("PGPASSWORD", &db.password)
        .unwrap()
        .var("PGDATABASE", database)
        .unwrap()
        .var("PORT", port.to_string())
        .unwrap()
        .var("LOGIN", &db.username)
        .unwrap()
        .var(
            "SQL",
            "ALTER TABLE durable ADD COLUMN note text;\nCREATE TABLE migrated (id int \
                 PRIMARY KEY);\nINSERT INTO migrated VALUES (1);\nINSERT INTO durable VALUES \
                 (3, 'written in the pod', 'migrated');\n",
        )
        .unwrap()
        .line("export PGPASSWORD PGDATABASE")
        .line(
            "printf '%s' \"$SQL\" | psql -X --no-password -v ON_ERROR_STOP=1 -At -h 127.0.0.1 \
                 -p \"$PORT\" -U \"$LOGIN\"",
        );
    let migration = exec_in(&bench.member, &application).await;
    assert!(
        migration.success(),
        "the project's own login migrates what the copy brought in: {}",
        migration.stderr
    );

    // The project comes back: what it wrote in its pod travels the
    // other way, schema included, and the native side ends up holding
    // exactly the member's rows.
    let member_fingerprint = member_admin.fingerprint(database, "durable").await;
    assert_ne!(member_fingerprint, native_fingerprint);
    // Replayed now, the same copy leaves the member what it wrote since.
    assert_eq!(
        copy_database(&bench, &into_container, &silent_emitter())
            .await
            .expect("a copy held is no failure"),
        Crossing::Held
    );
    assert_eq!(
        member_admin.fingerprint(database, "durable").await,
        member_fingerprint,
        "a held copy replaces nothing"
    );
    copy_database(
        &bench,
        &DataCopy {
            direction: CopyDirection::ToNative,
            ..into_container
        },
        &silent_emitter(),
    )
    .await
    .expect("the data crosses back");
    assert_eq!(
        native_admin.fingerprint(database, "durable").await,
        member_fingerprint,
        "the native instance holds exactly what the member held"
    );
    assert_eq!(
        member_admin.fingerprint(database, "durable").await,
        member_fingerprint,
        "the source side is only ever read"
    );
    assert_eq!(
        native_admin
            .run(Some(database), "SELECT count(*) FROM migrated;")
            .await
            .stdout
            .trim(),
        "1",
        "the table the migration created crossed with the rows"
    );

    // The native instance never knew the login of the `.env`: the way back
    // created it, and it owns what came back, so it migrates its own schema
    // there as it did in its pod (issue #762).
    let migration = as_login(
        &bench.native,
        &db,
        &db.password,
        "ALTER TABLE durable DROP COLUMN note;\nCREATE TABLE at_home (id int PRIMARY KEY);\n\
             INSERT INTO durable VALUES (4, 'written natively');\nSELECT count(*) FROM durable;",
    )
    .await;
    assert!(
        migration.success(),
        "the login of the `.env` works natively: {}",
        migration.stderr
    );
    assert_eq!(migration.stdout.trim(), "4");
    assert_eq!(
        native_admin
            .run(
                None,
                "SELECT rolsuper, rolcreatedb, rolcreaterole FROM pg_roles WHERE rolname = 'app';",
            )
            .await
            .stdout
            .trim(),
        "f|f|f",
        "the login gains nothing beyond its own database"
    );

    // A login that is already there is left as it is, and still gets the
    // database back.
    assert!(
        native_admin
            .run(None, "ALTER ROLE app CREATEDB;")
            .await
            .success()
    );
    copy_database(
        &bench,
        &DataCopy {
            direction: CopyDirection::ToNative,
            ..into_container
        },
        &silent_emitter(),
    )
    .await
    .expect("the data crosses back to an existing login");
    let again = as_login(
        &bench.native,
        &db,
        &db.password,
        "SELECT rolcreatedb FROM pg_roles WHERE rolname = current_user;\nSELECT count(*) FROM \
             durable;",
    )
    .await;
    assert_eq!(again.stdout.trim(), "t\n3", "{}", again.stderr);

    // A return that fails, here on an extension only a superuser creates,
    // puts back what the native instance held, and the login still owns it.
    assert!(
        member_admin
            .run(Some(database), "CREATE EXTENSION pg_stat_statements;")
            .await
            .success()
    );
    assert!(
        copy_database(
            &bench,
            &DataCopy {
                direction: CopyDirection::ToNative,
                ..into_container
            },
            &silent_emitter(),
        )
        .await
        .is_err(),
        "the login cannot create that extension"
    );
    let restored = as_login(
        &bench.native,
        &db,
        &db.password,
        "ALTER TABLE durable DROP COLUMN note;\nSELECT count(*) FROM durable;",
    )
    .await;
    assert_eq!(restored.stdout.trim(), "3", "{}", restored.stderr);
}
