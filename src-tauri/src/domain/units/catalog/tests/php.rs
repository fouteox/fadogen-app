use super::*;

#[test]
fn octane_php_member_starts_octane_without_watch() {
    // Octane opt-in (ADR 0014): Exec= replaces the image CMD with
    // octane:start on the FrankenPHP server, bound to the same
    // unprivileged HTTP port the pod publishes. Never --watch: the
    // FrankenPHP watcher is blind on a bind mount (ADR 0018), the
    // native watcher drives octane:reload instead. artisan is addressed
    // absolutely (the image workdir is not the mounted tree), quoted
    // for systemd's Exec= splitter because the path carries a space.
    let mut spec = spec();
    spec.octane = true;
    let unit = project_php(&spec);
    let rendered = unit.render();
    assert!(
        rendered.contains(
            "Exec=php \"/Users/dev/My Projects/myapp/artisan\" octane:start \
             --server=frankenphp --host=0.0.0.0 --port=8080\n"
        ),
        "missing octane:start Exec in:\n{rendered}"
    );
    assert!(!rendered.contains("--watch"), "octane must never --watch");
    assert!(
        !rendered.contains("--caddyfile"),
        "the image's Caddyfile breaks the worker path of a tree with spaces"
    );
}

#[test]
fn php_member_caches_revalidates_edits_and_reads_its_own_trusted_proxies() {
    // OPcache is on as natively, and the bind-mounted tree shows an
    // edit on the next request in both modes, the cache checking every
    // script each time. The classic mode's Caddyfile imports the trusted proxies
    // the member mounts, under the name `TRUSTED_PROXY` gives it. Octane
    // serves its own Caddyfile, which reads no TRUSTED_PROXY, and both
    // ride along unused there.
    let secret = php_member_trusted_proxies();
    for octane in [false, true] {
        let spec = ProjectPodSpec { octane, ..spec() };
        let unit = project_php(&spec);
        let rendered = unit.render();
        for line in [
            "Environment=PHP_OPCACHE_ENABLE=1\n",
            "Environment=PHP_OPCACHE_VALIDATE_TIMESTAMPS=1\n",
            "Environment=PHP_OPCACHE_REVALIDATE_FREQ=0\n",
            "Environment=TRUSTED_PROXY=fadogen\n",
        ] {
            assert!(rendered.contains(line), "missing {line:?} in:\n{rendered}");
        }
        assert_eq!(
            unit.secrets,
            vec![SecretMount {
                secret: secret.clone(),
                target: "/etc/frankenphp/trusted-proxy/fadogen.caddyfile".into(),
            }]
        );
    }
}

/// Whether `address` lies in the `trusted_proxies static` list of the
/// PHP member, read from the file it mounts as Caddy reads it: a
/// prefix holds an address of its own family only.
fn trusted_by_the_php_member(address: &str) -> bool {
    let content = php_member_trusted_proxies().content;
    let list = content
        .lines()
        .find_map(|line| line.trim().strip_prefix("trusted_proxies static "))
        .expect("the file holds a static list");
    let address: std::net::IpAddr = address.parse().unwrap();
    list.split_whitespace().any(|prefix| {
        let (network, bits) = prefix.split_once('/').expect("a CIDR prefix");
        let bits: u32 = bits.parse().unwrap();
        match (network.parse::<std::net::IpAddr>().unwrap(), address) {
            (std::net::IpAddr::V4(network), std::net::IpAddr::V4(address)) => {
                let mask = u32::MAX.checked_shl(32 - bits).unwrap_or(0);
                u32::from(network) & mask == u32::from(address) & mask
            }
            (std::net::IpAddr::V6(network), std::net::IpAddr::V6(address)) => {
                let mask = u128::MAX.checked_shl(128 - bits).unwrap_or(0);
                u128::from(network) & mask == u128::from(address) & mask
            }
            _ => false,
        }
    })
}

#[test]
fn php_member_trusts_every_peer_but_loopback_and_reads_only_x_forwarded_for() {
    // Every address a peer of the pod comes from: the guest's own on the
    // Linux bench, gvproxy's gateway in a Machine, a pod of the shared
    // network, and a host whose primary address is public, carrier
    // grade or IPv6.
    for peer in [
        "10.251.113.29",
        "192.168.127.1",
        "172.16.0.1",
        "203.0.113.9",
        "100.64.0.1",
        "0.0.0.1",
        "126.255.255.255",
        "128.0.0.1",
        "255.255.255.254",
        "2001:db8::1",
        "fd00::1",
        "fe80::1",
    ] {
        assert!(trusted_by_the_php_member(peer), "{peer} is not trusted");
    }
    // The address the Proxy local forwards, its own client's: the walk
    // must stop on it.
    for client in ["127.0.0.1", "127.255.255.254", "::1", "::ffff:127.0.0.1"] {
        assert!(!trusted_by_the_php_member(client), "{client} is trusted");
    }
    let content = php_member_trusted_proxies().content;
    assert!(content.contains("\n\ttrusted_proxies_strict\n"));
    assert!(content.contains("\n\tclient_ip_headers X-Forwarded-For\n"));
    assert!(!content.contains("CF-Connecting-IP"));
}

#[test]
fn php_8_6_runs_in_the_container_mode() {
    let spec = ProjectPodSpec {
        application_image: frankenphp_image("8.6").unwrap(),
        ..spec()
    };
    let unit = project_php(&spec);
    assert_eq!(unit.image.tag, "8.6.0-frankenphp-v5.2.4");
}

#[test]
fn classic_php_member_keeps_the_image_cmd() {
    // Without Octane the serversideup image runs its own FrankenPHP in
    // classic mode (ADR 0014): no Exec= override at all.
    let unit = project_php(&spec());
    assert!(!unit.render().contains("Exec="));
}

#[test]
fn php_member_pins_the_address_of_its_members_over_the_env() {
    // The .env may point at a Unix socket (DB_HOST=localhost with the
    // mysql driver) or a foreign hostname (db, redis), while the members
    // only listen on the pod loopback. Real environment variables outrank
    // the .env (phpdotenv's immutable writer, the MAIL_HOST mechanism):
    // the PHP member pins where each member is and the login it knows.
    let mut spec = spec();
    let database = mariadb();
    let cache = ProjectCache {
        engine: CacheEngine::Redis,
        image: cache_image(CacheEngine::Redis, "8").unwrap(),
        port: 6380,
        username: "app".into(),
        password: "secret".into(),
        redis_database: None,
        options: Vec::new(),
        prefixes: CachePrefixes::Known(vec!["app-database-".into()]),
    };
    spec.database = Some(&database);
    spec.cache = Some(&cache);
    let unit = project_php(&spec);
    let rendered = unit.render();
    for line in [
        "Environment=DB_HOST=127.0.0.1\n",
        "Environment=DB_PORT=3307\n",
        "Environment=DB_USERNAME=root\n",
        "Environment=DB_PASSWORD=\n",
        "Environment=DB_SOCKET=\n",
        "Environment=REDIS_URL=redis://app:secret@127.0.0.1:6380\n",
        "Environment=REDIS_HOST=127.0.0.1\n",
        "Environment=REDIS_PORT=6380\n",
        "Environment=REDIS_USERNAME=app\n",
        "Environment=REDIS_PASSWORD=secret\n",
    ] {
        assert!(rendered.contains(line), "missing {line:?} in:\n{rendered}");
    }

    // A pod without stateful members pins nothing.
    let bare = project_php(&self::spec());
    let rendered = bare.render();
    assert!(!rendered.contains("DB_HOST"));
    assert!(!rendered.contains("REDIS_HOST"));
}

#[test]
fn php_member_leaves_the_choice_of_the_database_to_a_test_suite() {
    // PHPUnit keeps a variable the environment already holds: Laravel's
    // phpunit.xml asks for SQLite in memory through these four, and a member
    // that pinned one of them sent RefreshDatabase to the development
    // database.
    for (scheme, options) in [
        (None, Vec::new()),
        (
            Some("mysql".to_string()),
            vec![("serverVersion".to_string(), "mariadb-11.8.2".to_string())],
        ),
    ] {
        let mut spec = spec();
        let mut database = mariadb();
        database.url_scheme = scheme;
        database.options = options;
        spec.database = Some(&database);
        let unit = project_php(&spec);
        for name in ["DB_CONNECTION", "DB_DATABASE", "DB_URL", "DATABASE_URL"] {
            assert!(
                unit.environment.iter().all(|variable| variable.key != name),
                "{name} is pinned"
            );
        }
    }
}

#[test]
fn a_url_that_does_not_reach_the_member_is_pinned_and_the_terminal_drops_it() {
    // A `.env` whose URL names a host of its own leaves the server no other
    // address, so the URL alone is pinned. The shim removes exactly those
    // variables from what a terminal runs, a test suite included.
    let mut spec = spec();
    let mut database = mariadb();
    database.foreign_url = true;
    spec.database = Some(&database);
    let unit = project_php(&spec);
    let pinned: Vec<&str> = unit
        .environment
        .iter()
        .map(|variable| variable.key.as_str())
        .filter(|name| ["DB_CONNECTION", "DB_DATABASE", "DB_URL", "DATABASE_URL"].contains(name))
        .collect();
    assert_eq!(pinned, fadogen_shim::projects::POD_SERVER_VARIABLES);
}

#[test]
fn php_member_rebuilds_urls_carrying_residual_options() {
    // The pinned URLs are rebuilt on the pod loopback and the derived
    // identity, residual options and Redis' logical database preserved
    // (the query still outranks the components on re-read, consistently
    // with the derivation).
    let mut spec = spec();
    let mut database = mariadb();
    database.foreign_url = true;
    database.options = vec![("charset".to_string(), "latin1".to_string())];
    let cache = ProjectCache {
        engine: CacheEngine::Redis,
        image: cache_image(CacheEngine::Redis, "8").unwrap(),
        port: 6379,
        username: String::new(),
        password: "secret".into(),
        redis_database: Some("5".to_string()),
        options: Vec::new(),
        prefixes: CachePrefixes::Known(vec!["app-database-".into()]),
    };
    spec.database = Some(&database);
    spec.cache = Some(&cache);
    let unit = project_php(&spec);
    let rendered = unit.render();
    assert!(
        rendered
            .contains("Environment=DB_URL=mariadb://root@127.0.0.1:3307/myapp?charset=latin1\n"),
        "missing rebuilt DB_URL in:\n{rendered}"
    );
    // Doctrine and pre-11 Laravel read DATABASE_URL: pinned alongside.
    assert!(
        rendered.contains(
            "Environment=DATABASE_URL=mariadb://root@127.0.0.1:3307/myapp?charset=latin1\n"
        ),
        "missing rebuilt DATABASE_URL in:\n{rendered}"
    );

    // Doctrine's MariaDB spelling keeps its mysql:// scheme in the
    // rebuild: Doctrine rejects a mariadb:// URL, the preserved
    // serverVersion option is its discriminator.
    let mut doctrine = mariadb();
    doctrine.foreign_url = true;
    doctrine.url_scheme = Some("mysql".to_string());
    doctrine.options = vec![("serverVersion".to_string(), "mariadb-11.8.2".to_string())];
    spec.database = Some(&doctrine);
    let unit = project_php(&spec);
    assert!(
        unit.render().contains(
            "Environment=DATABASE_URL=mysql://root@127.0.0.1:3307/myapp?serverVersion=mariadb-11.8.2\n"
        ),
        "missing mysql-scheme rebuild in:\n{}",
        unit.render()
    );
    assert!(
        rendered.contains("Environment=REDIS_URL=redis://:secret@127.0.0.1:6379/5\n"),
        "missing rebuilt REDIS_URL in:\n{rendered}"
    );
}
