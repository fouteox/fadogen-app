use super::super::*;

#[test]
fn any_redis_bearing_key_derives_the_cache() {
    for key in [
        "CACHE_STORE",
        "CACHE_DRIVER",
        "QUEUE_CONNECTION",
        "SESSION_DRIVER",
        "BROADCAST_CONNECTION",
        "BROADCAST_DRIVER",
    ] {
        let derived = derive_services(&format!("{key}=redis\n"), Dialect::Laravel);
        assert_eq!(derived.cache.expect(key).port, 6379, "{key}");
    }
    let derived = derive_services("CACHE_STORE=redis\nREDIS_PORT=6380\n", Dialect::Laravel);
    assert_eq!(derived.cache.expect("cache derived").port, 6380);
}

#[test]
fn non_redis_stores_derive_no_cache() {
    let env = "CACHE_STORE=database\nQUEUE_CONNECTION=database\nSESSION_DRIVER=file\n";
    assert_eq!(derive_services(env, Dialect::Laravel).cache, None);
}

#[test]
fn the_cache_password_travels_from_the_env() {
    // Laravel sends AUTH whenever REDIS_PASSWORD is non-null; a server
    // started without requirepass rejects that AUTH, so the credential
    // must reach the member. Absent means no authentication, Laravel's
    // default.
    let derived = derive_services(
        "SESSION_DRIVER=redis\nREDIS_PASSWORD=secret\n",
        Dialect::Laravel,
    );
    assert_eq!(derived.cache.expect("cache derived").password, "secret");

    let derived = derive_services("SESSION_DRIVER=redis\n", Dialect::Laravel);
    assert_eq!(derived.cache.expect("cache derived").password, "");
}

#[test]
fn a_redis_url_alone_derives_the_cache() {
    // Symfony wires its Redis-backed cache, sessions or Messenger
    // through REDIS_URL without any Laravel store key: the URL itself
    // is the request for the member.
    let env = "REDIS_URL=redis://:pw@127.0.0.1:6380
";
    let cache = derive_services(env, Dialect::Laravel)
        .cache
        .expect("cache derived");
    assert_eq!(cache.port, 6380);
    assert_eq!(cache.password, "pw");
}

#[test]
fn a_laravel_project_carries_the_prefixes_of_its_configuration() {
    // The rules themselves are `cache_prefixes`' own; what this holds
    // is that they reach the derived cache, read off the same `.env`.
    let env = "APP_NAME=\"Mon Café\"\nCACHE_STORE=redis\n";
    let cache = derive_services(env, Dialect::Laravel)
        .cache
        .expect("cache derived");
    assert_eq!(
        cache.prefixes,
        CachePrefixes::Known(vec![
            "mon-cafe-database-".into(),
            "mon_cafe_database_".into(),
            "mon_cafe_horizon:".into(),
        ])
    );
}

#[test]
fn a_symfony_project_carries_no_prefix_at_all() {
    // Symfony names its cache pools and its Messenger streams itself:
    // Fadogen does not know which keys belong to the project, so it
    // says so instead of guessing (ADR 0025).
    let env = "REDIS_URL=redis://127.0.0.1:6379\n";
    let cache = derive_services(env, Dialect::Symfony)
        .cache
        .expect("cache derived");
    assert_eq!(cache.prefixes, CachePrefixes::Unknown);
}

#[test]
fn an_explicit_empty_url_username_selects_the_default_user() {
    // parse_url reports a present empty user for redis://:secret@h, and
    // Laravel's null-filtered merge keeps it: the URL overrides the
    // split REDIS_USERNAME with the default user, no ACL user must be
    // fabricated from the fallback.
    let env = "SESSION_DRIVER=redis\nREDIS_URL=redis://:secret@127.0.0.1\nREDIS_USERNAME=app\n";
    let cache = derive_services(env, Dialect::Laravel)
        .cache
        .expect("cache derived");
    assert_eq!(cache.username, "");
    assert_eq!(cache.password, "secret");
}

#[test]
fn a_redis_messenger_dsn_derives_the_cache() {
    // Symfony Messenger's standard Redis transport requests the member
    // too; its DSN path is a stream name, never a logical database, and
    // REDIS_URL keeps priority for the connection identity when both
    // exist.
    let env = "MESSENGER_TRANSPORT_DSN=redis://:pw@127.0.0.1:6390/messages\n";
    let cache = derive_services(env, Dialect::Symfony)
        .cache
        .expect("cache derived");
    assert_eq!(cache.port, 6390);
    assert_eq!(cache.password, "pw");
    assert_eq!(cache.redis_database, None);

    let env = "MESSENGER_TRANSPORT_DSN=redis://127.0.0.1:6390/messages\nREDIS_URL=redis://127.0.0.1:6380\n";
    let cache = derive_services(env, Dialect::Symfony)
        .cache
        .expect("cache derived");
    assert_eq!(cache.port, 6380);

    // A non-redis transport requests nothing.
    let env = "MESSENGER_TRANSPORT_DSN=doctrine://default\n";
    assert_eq!(derive_services(env, Dialect::Symfony).cache, None);
}
