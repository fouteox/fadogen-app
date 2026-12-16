use super::*;
use crate::domain::services::mode::schema_dump;
/// The schema `schema:dump` writes for `db`, by Laravel 12.58's own
/// commands (`PostgresSchemaState`, `MySqlSchemaState`,
/// `MariaDbSchemaState`), run as the administrator the way a native
/// project's `root` login runs them.
fn schema_dump_script(db: &ProjectDatabase) -> Script {
    let mut script = Script::new();
    script
        .var("DB_PORT", db.port.to_string())
        .unwrap()
        .var("DB_DATABASE", &db.database)
        .unwrap()
        .line("set -eu");
    match db.engine {
        DatabaseEngine::PostgreSql => {
            script.var("PG_ADMIN", POSTGRES_ADMIN).unwrap();
            script.line(
                "dump() { pg_dump --no-owner --no-acl --port=\"$DB_PORT\" \
                     --username=\"$PG_ADMIN\" --dbname=\"$DB_DATABASE\" \"$@\"; }
dump --schema-only
dump -t migrations --data-only",
            );
        }
        DatabaseEngine::MySql | DatabaseEngine::MariaDb => {
            script
                .var("DB_ADMIN_PASSWORD", &db.administrator_password)
                .unwrap()
                .var("MYSQLDUMP", MysqlClient::Dump.binary(db.engine))
                .unwrap()
                .line(
                    "dump() { MYSQL_PWD=$DB_ADMIN_PASSWORD \"$MYSQLDUMP\" --protocol=socket \
                         --user=root --no-tablespaces --skip-add-locks --skip-comments \
                         --skip-set-charset --tz-utc \"$@\"; }",
                );
            if db.engine == DatabaseEngine::MySql {
                script.line(
                        "base() { dump --column-statistics=0 --set-gtid-purged=OFF \"$DB_DATABASE\" \"$@\"; }",
                    );
            } else {
                script.line("base() { dump \"$DB_DATABASE\" \"$@\"; }");
            }
            // `removeAutoIncrementingState` is a regex over the file.
            script.line(
                "base --routines --no-data | sed -E 's/ AUTO_INCREMENT=[0-9]+//'
base migrations --no-create-info --skip-extended-insert --skip-routines --compact \
                     --complete-insert",
            );
        }
    }
    script
}

/// A schema as a Laravel project migrates it: its `migrations` rows, a
/// table with an identity column and a unique index, and a view.
fn laravel_schema(engine: DatabaseEngine) -> &'static str {
    if engine == DatabaseEngine::PostgreSql {
        "CREATE TABLE migrations (id SERIAL PRIMARY KEY, migration VARCHAR(255) NOT NULL, \
             batch INTEGER NOT NULL); INSERT INTO migrations (migration, batch) VALUES \
             ('0001_01_01_000000_create_users_table', 1), ('2026_09_01_000000_create_posts', 1); \
             CREATE TABLE users (id BIGSERIAL PRIMARY KEY, email VARCHAR(255) NOT NULL UNIQUE); \
             CREATE VIEW user_emails AS SELECT email FROM users;"
    } else {
        "CREATE TABLE migrations (id INT UNSIGNED AUTO_INCREMENT PRIMARY KEY, migration \
             VARCHAR(255) NOT NULL, batch INT NOT NULL); INSERT INTO migrations (migration, batch) \
             VALUES ('0001_01_01_000000_create_users_table', 1), \
             ('2026_09_01_000000_create_posts', 1); CREATE TABLE users (id BIGINT UNSIGNED \
             AUTO_INCREMENT PRIMARY KEY, email VARCHAR(255) NOT NULL UNIQUE); \
             CREATE VIEW user_emails AS SELECT email FROM users;"
    }
}

/// Run only on an ephemeral CI host. A real `schema:dump` goes into an
/// empty database under the project's login, is never loaded twice, and
/// leaves a database the `.env` login writes to (issue #153).
#[tokio::test]
#[ignore = "requires an explicitly isolated Podman host; CI runs it"]
async fn pinned_images_load_a_laravel_schema_dump_as_the_project() {
    assert_eq!(
        std::env::var("FADOGEN_DISPOSABLE_DATABASE_TESTS").as_deref(),
        Ok("1")
    );
    for engine in [
        DatabaseEngine::MariaDb,
        DatabaseEngine::MySql,
        DatabaseEngine::PostgreSql,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut source = disposable_identity(dir.path(), engine);
        source.database = "migrated".into();
        source.username = "app".into();
        source.password = "app-secret".into();
        let container = start_member(&source).await;
        reconcile(&container, "unused", &source)
            .await
            .unwrap_or_else(|e| panic!("{engine:?}: {e}"));
        let migrated = app_query(&container, &source, laravel_schema(engine)).await;
        assert!(migrated.success(), "{engine:?}: {}", migrated.stderr);
        let dumped = run_script(&container, &schema_dump_script(&source)).await;
        assert!(dumped.success(), "{engine:?} dump: {}", dumped.stderr);
        let dump = dumped.stdout;
        assert!(dump.contains("migrations"), "{engine:?}: {dump}");

        // The database the pod gets on a fresh clone: reconciled, empty.
        let mut fresh = source.clone();
        fresh.database = "fresh".into();
        reconcile(&container, "unused", &fresh).await.unwrap();
        let loaded = run_script(
            &container,
            &schema_dump::load_script(&fresh, dump.as_bytes()).unwrap(),
        )
        .await;
        assert!(loaded.success(), "{engine:?} load: {}", loaded.stderr);
        assert_eq!(loaded.stdout.trim(), "loaded", "{engine:?}");

        // What `migrate` finds: the rows of its table, so it runs only
        // what came after the dump, and tables the login writes to.
        let written = app_query(
            &container,
            &fresh,
            "INSERT INTO users (email) VALUES ('a@example.test'); ALTER TABLE users ADD \
                 COLUMN name VARCHAR(255); SELECT COUNT(*) FROM migrations;",
        )
        .await;
        assert!(written.success(), "{engine:?} write: {}", written.stderr);
        // psql tags each statement before the count's own line.
        assert_eq!(
            written.stdout.trim().lines().last(),
            Some("2"),
            "{engine:?}"
        );
        if engine == DatabaseEngine::PostgreSql {
            let owner = app_query(
                &container,
                &fresh,
                "SELECT tableowner FROM pg_tables WHERE tablename = 'users';",
            )
            .await;
            assert_eq!(owner.stdout.trim(), POSTGRES_OWNER);
        }

        // A database that has a table is never loaded again.
        let again = run_script(
            &container,
            &schema_dump::load_script(&fresh, dump.as_bytes()).unwrap(),
        )
        .await;
        assert!(again.success(), "{engine:?}: {}", again.stderr);
        assert_eq!(again.stdout.trim(), "kept", "{engine:?}");
        let kept = app_query(&container, &fresh, "SELECT COUNT(*) FROM users;").await;
        assert_eq!(kept.stdout.trim(), "1", "{engine:?}: the row survives");

        // A dump that breaks halfway leaves no table behind, so the next
        // pass loads it again.
        let mut broken = source.clone();
        broken.database = "broken".into();
        reconcile(&container, "unused", &broken).await.unwrap();
        let failed = run_script(
            &container,
            &schema_dump::load_script(
                &broken,
                b"CREATE TABLE first (id INTEGER);\nTHIS IS NOT SQL;\n",
            )
            .unwrap(),
        )
        .await;
        assert_eq!(failed.code, Some(30), "{engine:?}: {}", failed.stdout);
        assert!(failed.stdout.trim().is_empty(), "{engine:?}");
        let count = if engine == DatabaseEngine::PostgreSql {
            "SELECT count(*) FROM pg_tables WHERE schemaname = 'public';"
        } else {
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE();"
        };
        let left = app_query(&container, &broken, count).await;
        assert_eq!(left.stdout.trim(), "0", "{engine:?}: {}", left.stderr);
    }
}
