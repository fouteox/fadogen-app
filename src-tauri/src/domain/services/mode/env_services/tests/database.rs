use super::super::*;

#[test]
fn a_fadogen_generated_mariadb_env_derives_the_database() {
    // The exact keys `build_env_values` writes for a MariaDB project.
    let env = "\
APP_URL=https://myapp.dev.localhost
DB_CONNECTION=mariadb
DB_HOST=127.0.0.1
DB_PORT=3306
DB_DATABASE=myapp
DB_USERNAME=root
DB_PASSWORD=
MAIL_MAILER=smtp
";
    let derived = derive_services(env, Dialect::Laravel);
    assert_eq!(
        derived.database,
        Some(DerivedDatabase {
            engine: DatabaseEngine::MariaDb,
            port: 3306,
            database: "myapp".into(),
            username: "root".into(),
            password: String::new(),
            options: Vec::new(),
            url_scheme: None,
            foreign_url: false,
            port_key: PortKey::Split("DB_PORT"),
            schema_connection: Some("mariadb".into()),
        })
    );
    assert_eq!(derived.cache, None);
}

#[test]
fn the_schema_dump_is_named_after_the_laravel_connection_alone() {
    // `migrate` names the dump after the connection, which a DB_URL
    // does not rename: its driver picks the engine, DB_CONNECTION
    // still picks the name.
    let named = |env: &str, dialect| {
        derive_services(env, dialect)
            .database
            .and_then(|database| database.schema_connection)
    };
    assert_eq!(
        named("DB_CONNECTION=pgsql\n", Dialect::Laravel).as_deref(),
        Some("pgsql")
    );
    assert_eq!(
        named(
            "DB_CONNECTION=tenant\nDB_URL=mysql://u:p@127.0.0.1:3306/app\n",
            Dialect::Laravel
        )
        .as_deref(),
        Some("tenant")
    );
    // Laravel's own default connection is sqlite, which has no member.
    assert_eq!(
        named("DB_URL=pgsql://u:p@127.0.0.1:5432/app\n", Dialect::Laravel),
        None
    );
    // Symfony has no schema dump of Laravel's kind.
    assert_eq!(
        named(
            "DB_CONNECTION=pgsql\nDATABASE_URL=postgresql://u:p@127.0.0.1:5432/app\n",
            Dialect::Symfony
        ),
        None
    );
}

#[test]
fn every_engine_spelling_of_db_connection_maps_to_its_engine() {
    for (connection, engine) in [
        ("mariadb", DatabaseEngine::MariaDb),
        ("mysql", DatabaseEngine::MySql),
        ("pgsql", DatabaseEngine::PostgreSql),
    ] {
        let derived = derive_services(&format!("DB_CONNECTION={connection}\n"), Dialect::Laravel);
        assert_eq!(
            derived.database.expect(connection).engine,
            engine,
            "{connection}"
        );
    }
}

#[test]
fn sqlite_and_unknown_connections_derive_no_database() {
    // SQLite lives in the project tree (bind mounted as is), and an
    // engine Fadogen cannot containerize must not fabricate a member.
    assert_eq!(
        derive_services("DB_CONNECTION=sqlite\n", Dialect::Laravel).database,
        None
    );
    assert_eq!(
        derive_services("DB_CONNECTION=sqlsrv\n", Dialect::Laravel).database,
        None
    );
    assert_eq!(
        derive_services("APP_NAME=x\n", Dialect::Laravel).database,
        None
    );
}

#[test]
fn missing_db_keys_fall_back_to_the_laravel_defaults() {
    // Laravel's config/database.php defaults: database `laravel`, user
    // `root`, empty password, engine default port. A .env that omits
    // them still connects natively, so the member must match.
    let derived = derive_services("DB_CONNECTION=pgsql\n", Dialect::Laravel);
    let database = derived.database.expect("database derived");
    assert_eq!(database.port, 5432);
    assert_eq!(database.database, "laravel");
    assert_eq!(database.username, "root");
    assert_eq!(database.password, "");

    let derived = derive_services("DB_CONNECTION=mysql\n", Dialect::Laravel);
    assert_eq!(derived.database.expect("database derived").port, 3306);
}

#[test]
fn an_unparseable_db_port_falls_back_to_the_engine_default() {
    let derived = derive_services("DB_CONNECTION=mariadb\nDB_PORT=null\n", Dialect::Laravel);
    assert_eq!(derived.database.expect("database derived").port, 3306);
}

#[test]
fn doctrine_server_version_discriminates_mariadb() {
    // Doctrine spells MariaDB as mysql:// plus serverVersion=mariadb-*:
    // the member must run MariaDB or migrations diverge from what the
    // preserved option makes Doctrine generate. The option stays in the
    // rebuilt URL.
    let env = "DATABASE_URL=mysql://root@127.0.0.1/app?serverVersion=mariadb-11.8.2
";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::MariaDb);
    assert_eq!(
        database.options,
        vec![("serverVersion".to_string(), "mariadb-11.8.2".to_string())]
    );

    let env = "DATABASE_URL=mysql://root@127.0.0.1/app?serverVersion=8.0.32
";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::MySql);

    // Symfony's version-first spelling discriminates too.
    let env = "DATABASE_URL=mysql://root@127.0.0.1/app?serverVersion=10.11.2-MariaDB
";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::MariaDb);
}

#[test]
fn an_unusable_db_url_falls_through_to_database_url() {
    // An empty or malformed DB_URL must not shadow a valid Doctrine
    // DATABASE_URL: each candidate is parsed in priority order.
    let env = "DB_URL=\nDATABASE_URL=pgsql://root@127.0.0.1:5433/app\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::PostgreSql);
    assert_eq!(database.port, 5433);

    let env = "DB_URL=not-a-url\nDATABASE_URL=mysql://root@127.0.0.1/app\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::MySql);
}

#[test]
fn the_original_url_scheme_is_carried_for_the_rebuild() {
    // Doctrine has no mariadb:// scheme: it spells MariaDB as mysql://
    // plus serverVersion. The rebuilt pinned URL must keep the reader's
    // original scheme even when the derived engine differs; without a
    // source URL there is nothing to carry.
    let env = "DATABASE_URL=mysql://root@127.0.0.1/app?serverVersion=mariadb-11.8.2\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::MariaDb);
    assert_eq!(database.url_scheme.as_deref(), Some("mysql"));

    let database = derive_services("DB_CONNECTION=mariadb\n", Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.url_scheme, None);

    // A ?driver= query override is the effective driver: the rebuilt
    // URL must carry it, or Laravel would re-read the original scheme
    // and speak the wrong protocol to the member.
    let env = "DB_URL=mysql://root@127.0.0.1:5432/app?driver=pgsql\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::PostgreSql);
    assert_eq!(database.url_scheme.as_deref(), Some("pgsql"));
}

#[test]
fn doctrine_database_url_is_a_fallback_source() {
    // Symfony projects (and Laravel 10 and earlier, whose config read
    // env('DATABASE_URL')) carry the connection as DATABASE_URL: it
    // derives through the same parser when DB_URL is absent, DB_URL
    // keeping priority.
    let env = "DATABASE_URL=mysql://app:pw@127.0.0.1:3307/foo?serverVersion=8.0.32
";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::MySql);
    assert_eq!(database.port, 3307);
    assert_eq!(database.database, "foo");
    assert_eq!(database.username, "app");
    assert_eq!(database.password, "pw");
    assert_eq!(
        database.options,
        vec![("serverVersion".to_string(), "8.0.32".to_string())]
    );

    let env = "DB_URL=mariadb://root@127.0.0.1/a
DATABASE_URL=pgsql://root@127.0.0.1/b
";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::MariaDb);
}
