use super::*;

#[tokio::test]
#[ignore = "requires an explicitly isolated Podman host; CI runs it"]
async fn a_mariadb_project_carries_its_data_across_both_switches() {
    a_project_of_the_mysql_family_carries_its_data(DatabaseEngine::MariaDb).await;
}

#[tokio::test]
#[ignore = "requires an explicitly isolated Podman host; CI runs it"]
async fn a_mysql_project_carries_its_data_across_both_switches() {
    a_project_of_the_mysql_family_carries_its_data(DatabaseEngine::MySql).await;
}

/// The copy of one engine of the mysql family, both ways, against the
/// image the catalog pins for its highest major. The two engines share
/// every line of this: the SQL, the checksum both sides must agree on
/// and the frame around them, only the binaries differ.
async fn a_project_of_the_mysql_family_carries_its_data(engine: DatabaseEngine) {
    assert_eq!(
        std::env::var("FADOGEN_DISPOSABLE_DATABASE_TESTS").as_deref(),
        Ok("1")
    );
    let dir = tempfile::tempdir().unwrap();
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let slug = format!("copy{}", &suffix[..8]);
    let major = catalog::highest_database_major(engine);
    let port = 3306;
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
        user: NATIVE_ADMINISTRATOR,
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
    // exactly as a switch into the Container mode creates it, before
    // anything crosses.
    database::reconcile(&bench, &bench.member, &db)
        .await
        .expect("the member's identity is reconciled");

    // The native instance answers and holds no database of that name yet:
    // there is nothing to copy (issue #761).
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
    assert_eq!(
        copy_database(&bench, &into_container, &silent_emitter())
            .await
            .expect("an absent database is no failure"),
        Crossing::NothingToCopy
    );

    // The project's data, on the native side it is about to leave.
    assert!(
        native_admin
            .run(
                None,
                &format!(
                    "CREATE DATABASE `{database}`; CREATE TABLE `{database}`.`durable` (id \
                         INT PRIMARY KEY, label VARCHAR(64)); INSERT INTO `{database}`.`durable` \
                         VALUES (1, 'native'), (2, 'data');"
                ),
            )
            .await
            .success()
    );
    let native_fingerprint = native_admin.fingerprint(database, "durable").await;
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

    // The project works in its pod, then comes back: what it wrote
    // there travels the other way, and the native side ends up holding
    // exactly the member's rows.
    assert!(
        member_admin
            .run(
                Some(database),
                "INSERT INTO `durable` VALUES (3, 'written in the pod');",
            )
            .await
            .success()
    );
    // A view belongs to the account that creates it, and answers nothing
    // on a server that does not know that account.
    let view = as_login(
        &bench.member,
        &db,
        &db.password,
        "CREATE VIEW `labels` AS SELECT `label` FROM `durable`;",
    )
    .await;
    assert!(view.success(), "the login creates a view: {}", view.stderr);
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

    // The identity the reconciliation created survives the copy: the
    // project's own login still reaches its database.
    let count = "SELECT COUNT(*) FROM `durable`;";
    let probe = as_login(&bench.member, &db, &db.password, count).await;
    assert!(probe.success(), "the project's own login: {}", probe.stderr);
    assert_eq!(probe.stdout.trim(), "3");

    // The native instance never knew that login: the way back created it,
    // and it reads, writes and migrates there as it did in its pod
    // (issue #762).
    let migration = as_login(
        &bench.native,
        &db,
        &db.password,
        "ALTER TABLE `durable` ADD COLUMN `note` TEXT; CREATE TABLE `at_home` (id INT PRIMARY \
             KEY); INSERT INTO `durable` VALUES (4, 'written natively', NULL); SELECT COUNT(*) \
             FROM `labels`;",
    )
    .await;
    assert!(
        migration.success(),
        "the login of the `.env` works natively: {}",
        migration.stderr
    );
    assert_eq!(migration.stdout.trim(), "4");
    let elsewhere = as_login(
        &bench.native,
        &db,
        &db.password,
        "CREATE DATABASE `elsewhere`;",
    )
    .await;
    assert!(
        !elsewhere.success(),
        "the login gains nothing beyond its own database"
    );

    // A login that is already there, under whichever host, keeps its hosts
    // and its password, and still gets the database.
    let its_own = fresh_password();
    assert!(
        native_admin
            .run(
                None,
                &format!(
                    "DROP USER 'app'@'127.0.0.1', 'app'@'localhost'; CREATE USER 'app'@'%' \
                         IDENTIFIED BY '{its_own}';"
                ),
            )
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
    let again = as_login(&bench.native, &db, &its_own, count).await;
    assert!(again.success(), "the existing login: {}", again.stderr);
    assert_eq!(again.stdout.trim(), "3");
    assert_eq!(
        native_admin
            .run(None, "SELECT host FROM mysql.user WHERE user = 'app';")
            .await
            .stdout
            .trim(),
        "%"
    );
}
