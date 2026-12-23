use super::super::*;

#[test]
fn db_url_overrides_the_split_settings_like_laravel() {
    // ConfigurationUrlParser: a DB_URL's driver, port, database and
    // credentials override the split keys (rawurldecoded), and the
    // components it omits keep falling back to them.
    let env = "\
DB_CONNECTION=mariadb
DB_URL=mysql://app:s%40cret@127.0.0.1:3307/foo
DB_PORT=3306
DB_DATABASE=bar
";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::MySql);
    assert_eq!(database.port, 3307);
    assert_eq!(database.database, "foo");
    assert_eq!(database.username, "app");
    assert_eq!(database.password, "s@cret");

    let env = "\
DB_URL=postgres://127.0.0.1
DB_PORT=5433
DB_DATABASE=bar
DB_USERNAME=root
DB_PASSWORD=pw
";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::PostgreSql);
    assert_eq!(database.port, 5433);
    assert_eq!(database.database, "bar");
    assert_eq!(database.username, "root");
    assert_eq!(database.password, "pw");
}

#[test]
fn an_unsupported_db_url_scheme_derives_no_database() {
    // The URL's driver wins over DB_CONNECTION (Laravel's merge): an
    // engine Fadogen cannot containerize must not fabricate a member from
    // the stale split key.
    let env = "DB_CONNECTION=mysql\nDB_URL=sqlsrv://sa@remote:1433/app\n";
    assert_eq!(derive_services(env, Dialect::Laravel).database, None);
    let env = "DB_CONNECTION=mysql\nDB_URL=sqlite:///var/db.sqlite\n";
    assert_eq!(derive_services(env, Dialect::Laravel).database, None);
}

#[test]
fn redis_url_overrides_port_and_password() {
    let env = "SESSION_DRIVER=redis\nREDIS_URL=redis://:secret@127.0.0.1:6380\nREDIS_PORT=6379\n";
    let cache = derive_services(env, Dialect::Laravel)
        .cache
        .expect("cache derived");
    assert_eq!(cache.port, 6380);
    assert_eq!(cache.password, "secret");

    // Components the URL omits keep the split keys.
    let env =
        "SESSION_DRIVER=redis\nREDIS_URL=redis://127.0.0.1\nREDIS_PORT=6380\nREDIS_PASSWORD=pw\n";
    let cache = derive_services(env, Dialect::Laravel)
        .cache
        .expect("cache derived");
    assert_eq!(cache.port, 6380);
    assert_eq!(cache.password, "pw");
}

#[test]
fn db_url_query_options_override_the_url_components() {
    // ConfigurationUrlParser merges getQueryOptions LAST
    // (array_merge($config, primary, query)): a query option outranks
    // the URL component it duplicates, driver included.
    let env = "DB_URL=mysql://root@127.0.0.1/laravel?port=3307\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.port, 3307);

    let env = "DB_URL=mysql://root@127.0.0.1:3308/laravel?port=3307&password=qs%20pw\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.port, 3307);
    assert_eq!(database.password, "qs pw");

    let env = "DB_URL=mysql://root@127.0.0.1:5432/laravel?driver=pgsql\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::PostgreSql);
}

#[test]
fn redis_url_username_is_derived_for_acl_auth() {
    // A non-default ACL user in REDIS_URL makes Laravel send
    // `AUTH user pass`: the member must know the username to create
    // the matching ACL user.
    let env = "SESSION_DRIVER=redis\nREDIS_URL=redis://app:secret@127.0.0.1:6379\n";
    let cache = derive_services(env, Dialect::Laravel)
        .cache
        .expect("cache derived");
    assert_eq!(cache.username, "app");
    assert_eq!(cache.password, "secret");

    // No username: the default user authenticates via requirepass.
    let env = "SESSION_DRIVER=redis\nREDIS_URL=redis://:secret@127.0.0.1\n";
    let cache = derive_services(env, Dialect::Laravel)
        .cache
        .expect("cache derived");
    assert_eq!(cache.username, "");
}

#[test]
fn the_split_redis_username_derives_acl_auth_too() {
    // config/database.php reads REDIS_USERNAME: Laravel sends
    // `AUTH app secret` from the split keys alone, so the ACL user
    // must derive without a REDIS_URL as well. The URL component still
    // wins when both exist, and `default` reads as the default user.
    let env = "SESSION_DRIVER=redis\nREDIS_USERNAME=app\nREDIS_PASSWORD=secret\n";
    let cache = derive_services(env, Dialect::Laravel)
        .cache
        .expect("cache derived");
    assert_eq!(cache.username, "app");
    assert_eq!(cache.password, "secret");

    let env = "SESSION_DRIVER=redis\nREDIS_USERNAME=default\nREDIS_PASSWORD=secret\n";
    assert_eq!(
        derive_services(env, Dialect::Laravel)
            .cache
            .expect("cache")
            .username,
        ""
    );

    let env = "SESSION_DRIVER=redis\nREDIS_URL=redis://urluser:pw@127.0.0.1\nREDIS_USERNAME=app\n";
    assert_eq!(
        derive_services(env, Dialect::Laravel)
            .cache
            .expect("cache")
            .username,
        "urluser"
    );
}

#[test]
fn residual_url_options_and_the_redis_logical_database_are_derived() {
    // Laravel applies every non-identity query option of a connection
    // URL, and a REDIS_URL path selects the logical database: both must
    // survive the normalization (the pinned URL is rebuilt from them),
    // while the identity keys are absorbed into the derived fields.
    let env = "DB_URL=mysql://root@127.0.0.1/mydb?charset=latin1&port=3307\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(database.port, 3307);
    assert_eq!(
        database.options,
        vec![("charset".to_string(), "latin1".to_string())]
    );

    let env = "SESSION_DRIVER=redis\nREDIS_URL=redis://:pw@127.0.0.1:6380/5?timeout=3\n";
    let cache = derive_services(env, Dialect::Laravel)
        .cache
        .expect("cache derived");
    assert_eq!(cache.redis_database.as_deref(), Some("5"));
    assert_eq!(
        cache.options,
        vec![("timeout".to_string(), "3".to_string())]
    );

    // Topology keys are consumed, never preserved: a residual
    // ?host= or ?unix_socket= would override the rebuilt loopback URL
    // on Laravel's query-last merge.
    let env =
        "DB_URL=mysql://root@10.0.0.9/mydb?host=db&unix_socket=/tmp/mysql.sock&charset=utf8\n";
    let database = derive_services(env, Dialect::Laravel)
        .database
        .expect("database derived");
    assert_eq!(
        database.options,
        vec![("charset".to_string(), "utf8".to_string())]
    );

    // No URL: nothing residual to carry.
    let derived = derive_services(
        "DB_CONNECTION=mariadb\nSESSION_DRIVER=redis\n",
        Dialect::Laravel,
    );
    assert!(derived.database.expect("database").options.is_empty());
    let cache = derived.cache.expect("cache");
    assert_eq!(cache.redis_database, None);
    assert!(cache.options.is_empty());
}

#[test]
fn the_port_key_names_whichever_key_actually_spells_the_port_out() {
    // What a native switch plan rewrites when the member comes back on
    // another port (ADR 0025).
    let split = derive_services(
        "DB_CONNECTION=mariadb\nDB_PORT=3306\nREDIS_URL=redis://127.0.0.1\nCACHE_STORE=redis\n",
        Dialect::Laravel,
    );
    assert_eq!(
        split.database.expect("database").port_key,
        PortKey::Split("DB_PORT")
    );
    // The URL has no port of its own: REDIS_PORT is what carries it.
    assert_eq!(
        split.cache.expect("cache").port_key,
        PortKey::Split("REDIS_PORT")
    );

    let urls = derive_services(
        "DB_URL=mysql://root@127.0.0.1:3306/app\nREDIS_URL=redis://127.0.0.1:6379\n\
             CACHE_STORE=redis\n",
        Dialect::Laravel,
    );
    assert_eq!(
        urls.database.expect("database").port_key,
        PortKey::Url("DB_URL")
    );
    assert_eq!(
        urls.cache.expect("cache").port_key,
        PortKey::Url("REDIS_URL")
    );

    let doctrine = derive_services(
        "DATABASE_URL=\"postgresql://app@127.0.0.1:5432/app?serverVersion=18\"\n",
        Dialect::Symfony,
    );
    assert_eq!(
        doctrine.database.expect("database").port_key,
        PortKey::Url("DATABASE_URL")
    );

    // A Messenger transport DSN alone: its stream name and its
    // transport options are not derived, so the DSN cannot be rebuilt.
    let messenger = derive_services(
        "MESSENGER_TRANSPORT_DSN=redis://127.0.0.1:6379/messages\n",
        Dialect::Symfony,
    );
    assert_eq!(
        messenger.cache.expect("cache").port_key,
        PortKey::MessengerDsn
    );
}

#[test]
fn a_url_is_foreign_when_a_client_in_the_pod_does_not_reach_the_member_through_it() {
    // The member listens on the IPv4 loopback of its pod. A mysql client
    // reads `localhost` as its own Unix socket, libpq resolves it, and the
    // query outranks the authority.
    for (env, foreign) in [
        ("DB_CONNECTION=mysql\nDB_HOST=db\n", false),
        ("DB_URL=mysql://root@127.0.0.1:3306/app\n", false),
        (
            "DATABASE_URL=mysql://root@127.0.0.1:3306/app?serverVersion=8\n",
            false,
        ),
        ("DB_URL=mysql://root@localhost:3306/app\n", true),
        ("DB_URL=pgsql://root@localhost:5432/app\n", false),
        ("DB_URL=pgsql://root@db:5432/app\n", true),
        ("DB_URL=pgsql://root@[::1]:5432/app\n", true),
        ("DB_URL=mysql:///app\n", true),
        ("DB_URL=mysql://root@127.0.0.1/app?host=db\n", true),
        (
            "DB_URL=mysql://root@127.0.0.1/app?unix_socket=/run/mysqld.sock\n",
            true,
        ),
    ] {
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.foreign_url, foreign, "{env}");
    }
}
