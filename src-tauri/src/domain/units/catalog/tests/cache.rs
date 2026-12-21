use super::*;

#[test]
fn project_cache_volume_renders_as_expected() {
    // Redis and Valkey get a named volume too: the per-mode data rule
    // applies uniformly to every stateful service (ADR 0016).
    let mut spec = spec();
    let cache = redis();
    spec.cache = Some(&cache);
    let (volume, _) = project_cache(&spec).expect("cache requested");
    assert_eq!(
        volume.file_name(),
        "fadogen-myapp-a1b2c3d4-redis8-data.volume"
    );
    let expected = "\
[Unit]
Description=Fadogen project myapp cache data

[Volume]
VolumeName=fadogen-myapp-a1b2c3d4-redis8-data
";
    assert_eq!(volume.render(), expected);
}

#[test]
fn redis_container_renders_as_expected() {
    // The redis image has no port env: Exec= replaces the image CMD to
    // pass --port, so the member listens on the .env's REDIS_PORT inside
    // the pod. /data is the image workdir where dump.rdb lands.
    let mut spec = spec();
    let cache = ProjectCache {
        engine: CacheEngine::Redis,
        image: cache_image(CacheEngine::Redis, "8").unwrap(),
        port: 6380,
        username: String::new(),
        password: String::new(),
        redis_database: None,
        options: Vec::new(),
        prefixes: CachePrefixes::Known(vec!["app-database-".into()]),
    };
    spec.cache = Some(&cache);
    let (_, unit) = project_cache(&spec).expect("cache requested");
    assert_eq!(unit.file_name(), "fadogen-myapp-cache.container");
    let expected = format!(
        "\
[Unit]
Description=Fadogen project myapp cache

[Container]
Image={image}
ContainerName=fadogen-myapp-cache
Pod=fadogen-myapp.pod
Exec=redis-server --port 6380
Volume=fadogen-myapp-a1b2c3d4-redis8-data.volume:/data

[Service]
Restart=always
TimeoutStartSec=90
",
        image = cache.image.reference()
    );
    assert_eq!(unit.render(), expected);
}

#[test]
fn valkey_container_renders_as_expected() {
    let mut spec = spec();
    let cache = ProjectCache {
        engine: CacheEngine::Valkey,
        image: cache_image(CacheEngine::Valkey, "9").unwrap(),
        port: 6379,
        username: String::new(),
        password: String::new(),
        redis_database: None,
        options: Vec::new(),
        prefixes: CachePrefixes::Known(vec!["app-database-".into()]),
    };
    spec.cache = Some(&cache);
    let (_, unit) = project_cache(&spec).expect("cache requested");
    let expected = format!(
        "\
[Unit]
Description=Fadogen project myapp cache

[Container]
Image={image}
ContainerName=fadogen-myapp-cache
Pod=fadogen-myapp.pod
Exec=valkey-server --port 6379
Volume=fadogen-myapp-a1b2c3d4-valkey9-data.volume:/data

[Service]
Restart=always
TimeoutStartSec=90
",
        image = cache.image.reference()
    );
    assert_eq!(unit.render(), expected);
}

#[test]
fn a_cache_password_becomes_requirepass() {
    // Laravel sends AUTH whenever REDIS_PASSWORD is non-null: the
    // server must be started with the same credential. The word is
    // quoted for systemd's Exec= splitter, so whitespace and quotes in
    // the password survive the round trip.
    let mut spec = spec();
    let cache = ProjectCache {
        engine: CacheEngine::Redis,
        image: cache_image(CacheEngine::Redis, "8").unwrap(),
        port: 6379,
        username: String::new(),
        password: "secret".into(),
        redis_database: None,
        options: Vec::new(),
        prefixes: CachePrefixes::Known(vec!["app-database-".into()]),
    };
    spec.cache = Some(&cache);
    let (_, unit) = project_cache(&spec).expect("cache requested");
    assert!(
        unit.render()
            .contains("Exec=redis-server --port 6379 --requirepass secret\n")
    );

    let cache = ProjectCache {
        engine: CacheEngine::Valkey,
        image: cache_image(CacheEngine::Valkey, "9").unwrap(),
        port: 6379,
        username: String::new(),
        password: "p w\"x".into(),
        redis_database: None,
        options: Vec::new(),
        prefixes: CachePrefixes::Known(vec!["app-database-".into()]),
    };
    spec.cache = Some(&cache);
    let (_, unit) = project_cache(&spec).expect("cache requested");
    assert!(
        unit.render()
            .contains("Exec=valkey-server --port 6379 --requirepass \"p w\\\"x\"\n")
    );
}

#[test]
fn a_non_default_cache_user_becomes_an_acl_user() {
    // REDIS_URL can name an ACL user: Laravel then sends
    // `AUTH user pass`, which requirepass alone (the default user)
    // rejects. The server is started with the matching ACL user
    // instead, full access like the native single-user setup.
    let mut spec = spec();
    let cache = ProjectCache {
        engine: CacheEngine::Redis,
        image: cache_image(CacheEngine::Redis, "8").unwrap(),
        port: 6379,
        username: "app".into(),
        password: "secret".into(),
        redis_database: None,
        options: Vec::new(),
        prefixes: CachePrefixes::Known(vec!["app-database-".into()]),
    };
    spec.cache = Some(&cache);
    let (_, unit) = project_cache(&spec).expect("cache requested");
    assert!(
        unit.render()
            .contains("Exec=redis-server --port 6379 --user app on >secret ~* &* +@all\n")
    );
}

#[test]
fn a_control_character_in_the_cache_password_is_c_escaped_in_exec() {
    // Same rule as the Environment= values: a decoded `\n` must not
    // split the Exec= directive across physical lines; systemd
    // C-unescapes it back inside the quotes.
    let mut spec = spec();
    let cache = ProjectCache {
        engine: CacheEngine::Redis,
        image: cache_image(CacheEngine::Redis, "8").unwrap(),
        port: 6379,
        username: String::new(),
        password: "a\nb".into(),
        redis_database: None,
        options: Vec::new(),
        prefixes: CachePrefixes::Known(vec!["app-database-".into()]),
    };
    spec.cache = Some(&cache);
    let (_, unit) = project_cache(&spec).expect("cache requested");
    assert!(
        unit.render()
            .contains("Exec=redis-server --port 6379 --requirepass \"a\\nb\"\n")
    );
}
