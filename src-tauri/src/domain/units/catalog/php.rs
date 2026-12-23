use super::{
    APPLICATION_HTTP_PORT, ContainerUnit, EnvVar, GARAGE_MEMBER_S3_PORT, POD_LOOPBACK,
    PROJECT_START_TIMEOUT_SECONDS, PhpConfig, PodmanSecret, ProjectDatabase, ProjectPodSpec,
    RestartPolicy, SecretMount, SharedEndpoint, VolumeMount, assert_shell_safe_slug,
    project_php_container_name, project_pod_unit_name, rebuild_connection_url,
};
use crate::domain::services::mailpit::MAILPIT_SMTP_PORT;

/// Where the image's Caddyfile imports its trusted proxies from, the file
/// named after `TRUSTED_PROXY` (`etc/frankenphp/Caddyfile` of
/// serversideup/php v5.2.4).
const PHP_MEMBER_TRUSTED_PROXY_DIR: &str = "/etc/frankenphp/trusted-proxy";

/// The `TRUSTED_PROXY` of the PHP member, the name of the file it mounts in
/// [`PHP_MEMBER_TRUSTED_PROXY_DIR`]: no file of the image bears it, so a
/// member created without the mount fails to start instead of serving on
/// another list.
const PHP_MEMBER_TRUSTED_PROXY: &str = "fadogen";

/// The trusted proxies of the PHP member's Caddy, global options of its
/// Caddyfile.
///
/// The pod publishes its port on the host loopback alone, so every peer
/// of the member is a local process: the Proxy local, or a request
/// straight to the published port. Each reaches the member from whatever
/// address the platform's network translation gives the host: under the
/// pasta of a Linux host, the host's primary address, measured at the bench
/// as the guest's own and a public one on some desktops. The list trusts
/// every unicast address but loopback, written as the IPv4 blocks around
/// 127.0.0.0/8 and the IPv6 global, unique local and link-local ranges.
/// The Proxy local rewrites `X-Forwarded-For` with the address of its own
/// client, a loopback address, so the strict walk stops on it and
/// REMOTE_ADDR is that address, as natively, where PHP-FPM gets the
/// client of the same Caddy. No other header is read: the image's default
/// list reads `CF-Connecting-IP` first, which any client can send through
/// the Proxy local, and its `local` list trusts loopback too, so the walk
/// passes over the forwarded address and reports the peer.
const PHP_MEMBER_TRUSTED_PROXIES: &str = "\
servers {
\ttrusted_proxies static 0.0.0.0/2 64.0.0.0/3 96.0.0.0/4 112.0.0.0/5 120.0.0.0/6 124.0.0.0/7 126.0.0.0/8 128.0.0.0/1 2000::/3 fc00::/7 fe80::/10
\ttrusted_proxies_strict
\tclient_ip_headers X-Forwarded-For
}
";

/// The secret holding [`PHP_MEMBER_TRUSTED_PROXIES`], which every PHP
/// member mounts.
pub fn php_member_trusted_proxies() -> PodmanSecret {
    PodmanSecret::content_addressed("fadogen-trusted-proxies", PHP_MEMBER_TRUSTED_PROXIES)
}

/// The project's application container, a member of the project pod.
///
/// Built on the FrankenPHP variant of serversideup/php in classic mode, so a
/// request has the same per-request semantics as the native FPM. The project
/// tree is bind mounted at its absolute host path, vendor included, and the
/// webroot env var points inside it: caches and symlinks with absolute paths
/// survive the native/container switch (ADR 0014). The container starts
/// without any watcher; file watching stays native (ADR 0018).
pub fn project_php(spec: &ProjectPodSpec) -> ContainerUnit {
    assert_shell_safe_slug(spec.slug);
    let pod_name = project_pod_unit_name(spec.slug);
    let name = project_php_container_name(spec.slug);
    let mut unit = ContainerUnit::new(&name, spec.application_image.clone());
    unit.description = Some(format!("Fadogen project {} PHP", spec.slug));
    unit.container_name = Some(name);
    unit.pod = Some(pod_name);
    unit.user = spec.host.php_user;
    let path = spec.path;
    let webroot = spec.webroot;
    unit.environment = vec![
        // The image is told the app lives outside /var/www/html, as its
        // documentation requires for a different mount point.
        EnvVar::new("APP_BASE_DIR", path),
        // The image's Caddyfile substitutes {$CADDY_SERVER_ROOT} textually
        // before tokenizing, so a bare path with spaces splits into several
        // arguments ("root: too many arguments", verified against the real
        // image). The literal double quotes travel into the Caddyfile and
        // keep the path one token.
        EnvVar::new("CADDY_SERVER_ROOT", format!("\"{webroot}\"")),
        // OPcache on, as native PHP-FPM serves the project, the image
        // defaulting it to off (#481). The tree is a bind mount the user
        // edits, so the cache checks every script it holds on every
        // request: the image's v5 defaults to never checking, and PHP's
        // own two seconds would serve an edit stale to a page reloaded the
        // moment it is saved. The native php.ini revalidates as often.
        EnvVar::new("PHP_OPCACHE_ENABLE", "1"),
        EnvVar::new("PHP_OPCACHE_VALIDATE_TIMESTAMPS", "1"),
        EnvVar::new("PHP_OPCACHE_REVALIDATE_FREQ", "0"),
        // In the classic mode, the image's Caddyfile takes REMOTE_ADDR from
        // the client address Caddy resolves through its trusted proxies, the
        // file `trusted-proxy/<TRUSTED_PROXY>.caddyfile` it imports. The
        // member reads the one [`php_member_trusted_proxies`] mounts below,
        // so REMOTE_ADDR is the loopback address of the Proxy local's own
        // client, as natively. Octane serves its own Caddyfile, which reads
        // none of this, so REMOTE_ADDR is the TCP peer there.
        EnvVar::new("TRUSTED_PROXY", PHP_MEMBER_TRUSTED_PROXY),
    ];
    unit.secrets = vec![SecretMount {
        secret: php_member_trusted_proxies(),
        target: format!("{PHP_MEMBER_TRUSTED_PROXY_DIR}/{PHP_MEMBER_TRUSTED_PROXY}.caddyfile"),
    }];
    application_environment(spec, &mut unit, path);
    // Octane opt-in: Exec= replaces the image's classic-mode CMD with
    // octane:start on FrankenPHP, bound to the same unprivileged HTTP port
    // the pod publishes. Never --watch, the FrankenPHP watcher is blind on
    // a bind mount, the native watcher drives octane:reload instead
    // (ADR 0018). artisan is addressed absolutely: the image workdir is not
    // the mounted tree, and the path (spaces possible) is quoted for
    // systemd's Exec= splitter. Octane serves its own Caddyfile, not the
    // image's `--caddyfile=/etc/frankenphp/Caddyfile`: that one names the
    // worker `"{$CADDY_SERVER_ROOT}/frankenphp-worker.php"`, and the quotes
    // CADDY_SERVER_ROOT carries above split that token for a tree with
    // spaces, where Octane's own quotes the path it sets itself.
    if spec.octane {
        let artisan = super::super::quadlet::quote_word(&format!("{path}/artisan"));
        unit.exec = Some(format!(
            "php {artisan} octane:start --server=frankenphp --host=0.0.0.0 \
             --port={APPLICATION_HTTP_PORT}"
        ));
    }
    unit.restart = Some(RestartPolicy::Always);
    unit.start_timeout_seconds = Some(PROJECT_START_TIMEOUT_SECONDS);
    unit
}

/// The `PHP_*` variables of the serversideup image derived from the user's
/// native PHP settings (issue #56), so both modes run the same limits. Every
/// name below is documented in the image's environment variable
/// specification; a native setting without a documented variable is never
/// invented. The image's own defaults (`PHP_DISPLAY_ERRORS=Off`,
/// `PHP_MEMORY_LIMIT=256M`, ...) are production-oriented and would turn a
/// dev exception into a blank page after the switch.
///
/// Mirrors the native php.ini the settings write (`php::config`): errors on
/// screen with `E_ALL`, the image documents a numeric level, and `E_ALL` is
/// 32767 on every PHP line the catalog pins, and `post_max_size` synced to
/// `upload_max_filesize` like the native writer. All values are rendered
/// from integers, so none can carry the `%` systemd specifiers escape.
pub(super) fn php_ini_environment(config: &PhpConfig) -> Vec<EnvVar> {
    vec![
        EnvVar::new("PHP_DISPLAY_ERRORS", "On"),
        EnvVar::new("PHP_ERROR_REPORTING", "32767"),
        EnvVar::new(
            "PHP_UPLOAD_MAX_FILE_SIZE",
            format!("{}M", config.upload_max_filesize),
        ),
        EnvVar::new(
            "PHP_POST_MAX_SIZE",
            format!("{}M", config.upload_max_filesize),
        ),
        EnvVar::new("PHP_MEMORY_LIMIT", format!("{}M", config.memory_limit)),
    ]
}

pub(super) fn application_environment(spec: &ProjectPodSpec, unit: &mut ContainerUnit, path: &str) {
    // Mailpit is native only (ADR 0025): from a pod member, 127.0.0.1 is
    // the pod itself, so the shared SMTP is reached on the host gateway,
    // where the native binary sees the connection come from the host
    // loopback. A real environment variable overrides the project's .env
    // value.
    if let Some(gateway) = spec.host.gateway {
        unit.environment.extend([
            EnvVar::new("MAIL_HOST", gateway),
            EnvVar::new(
                "MAILER_DSN",
                format!("smtp://{gateway}:{MAILPIT_SMTP_PORT}"),
            ),
        ]);
    }
    // Typesense, Garage and Reverb are shared native services too
    // (ADR 0025), reached the same way and by the same rule: a real
    // environment variable outranks the `.env`, and only the host it
    // names has to move, every port the `.env` carries is already the
    // native one the host listens on. Where the platform has no native
    // build of Typesense or Garage the pod carries the service itself, and
    // the host that moves is the pod loopback, gateway or not.
    //
    // The image leaves `$_ENV` empty (`variables_order=GPCS`), which
    // costs these nothing: Laravel's `Env` builds its repository from
    // phpdotenv's default adapters, `$_SERVER` and `getenv()`, and the
    // published config files read every key below through `env()`,
    // `config/broadcasting.php` and `config/filesystems.php` of the
    // Reverb archive say so verbatim.
    if spec.typesense
        && let Some(host) = spec
            .typesense_member
            .map(|_| POD_LOOPBACK)
            .or(spec.host.gateway)
    {
        unit.environment.push(EnvVar::new("TYPESENSE_HOST", host));
    }
    if let Some(endpoint) = spec.s3_endpoint {
        if spec.garage_member.is_some() {
            // The member listens on its own constant port in plain HTTP,
            // whatever the `.env` says of the native one.
            let member = SharedEndpoint {
                scheme: "http".into(),
                port: Some(GARAGE_MEMBER_S3_PORT),
                path: endpoint.path.clone(),
            };
            unit.environment
                .push(EnvVar::new("AWS_ENDPOINT", member.on_host(POD_LOOPBACK)));
        } else if let Some(gateway) = spec.host.gateway {
            unit.environment
                .push(EnvVar::new("AWS_ENDPOINT", endpoint.on_host(gateway)));
        }
    }
    // Reverb is the one whose `.env` address is not the native server's:
    // the generation writes the Proxy local's name, which a pod neither
    // resolves nor trusts a certificate from. The member joins the
    // server itself instead, on the address the resolution decided. The
    // app credentials are constants of the single published application
    // and hold on both sides, so only this address moves.
    if let Some(gateway) = spec.host.gateway
        && let Some(reverb) = spec.reverb
    {
        unit.environment.extend([
            EnvVar::new("REVERB_HOST", gateway),
            EnvVar::new("REVERB_PORT", reverb.port.to_string()),
            EnvVar::new("REVERB_SCHEME", &reverb.scheme),
        ]);
    }
    if !spec.server.is_compiled() {
        unit.environment
            .extend(php_ini_environment(&spec.php_config));
    }
    // The .env may point at a Unix socket (DB_HOST=localhost with the mysql
    // driver) or a foreign hostname (db, redis), while the stateful members
    // only listen on the pod loopback. Real environment variables outrank
    // the .env (phpdotenv's immutable writer, the same mechanism as
    // MAIL_HOST above): the address of the member and its login are pinned,
    // host normalized to the pod loopback, socket cleared.
    if let Some(database) = spec.database {
        unit.environment.extend([
            EnvVar::new("DB_HOST", "127.0.0.1"),
            EnvVar::new("DB_PORT", database.port.to_string()),
            EnvVar::new("DB_USERNAME", &database.username),
            EnvVar::new("DB_PASSWORD", &database.password),
            EnvVar::new("DB_SOCKET", ""),
        ]);
        if spec.server.is_compiled() {
            pin_database_choice(spec.server, database, unit);
        } else if database.foreign_url {
            pin_database_url(database.engine.connection_name(), database, unit);
        }
    }
    if let Some(cache) = spec.cache {
        // Same rule, plus the logical database the REDIS_URL path selects.
        let redis_url = rebuild_connection_url(
            "redis",
            &cache.username,
            &cache.password,
            cache.port,
            cache.redis_database.as_deref(),
            &cache.options,
        );
        unit.environment.extend([
            EnvVar::new("REDIS_URL", redis_url),
            EnvVar::new("REDIS_HOST", "127.0.0.1"),
            EnvVar::new("REDIS_PORT", cache.port.to_string()),
            EnvVar::new("REDIS_USERNAME", &cache.username),
            EnvVar::new("REDIS_PASSWORD", &cache.password),
        ]);
    }
    let mut project = VolumeMount::host_path(path, path);
    project.relabel = spec.host.project_relabel;
    unit.volumes.push(project);
}

/// Which database a compiled server opens, pinned whole: its process is the
/// only one that runs in the member.
///
/// A PHP member never gets these. A test suite runs in it, from the
/// project's terminal, and chooses its own database, the in-memory SQLite of
/// Laravel's `phpunit.xml` first: PHPUnit leaves a variable the environment
/// already holds as it is, so a pinned `DB_CONNECTION` or `DB_DATABASE`
/// would send `RefreshDatabase` to empty the development database. The
/// `.env` the project loads says the same as they would.
fn pin_database_choice(
    server: crate::domain::projects::server::ProjectServer,
    database: &ProjectDatabase,
    unit: &mut ContainerUnit,
) {
    let connection = if database.engine == super::DatabaseEngine::PostgreSql {
        "postgres"
    } else {
        database.engine.connection_name()
    };
    pin_database_url(connection, database, unit);
    // Laravel Go uses DATABASE_URL and treats DB_CONNECTION as a named connection.
    if server != crate::domain::projects::server::ProjectServer::LaravelGo {
        unit.environment
            .push(EnvVar::new("DB_CONNECTION", connection));
    }
    unit.environment
        .push(EnvVar::new("DB_DATABASE", &database.database));
}

/// Pins the connection URL, rebuilt on the derived identity and the pod
/// loopback, residual options (a charset, serverVersion, ...) preserved.
/// Doctrine and pre-11 Laravel read `DATABASE_URL`, Laravel since reads
/// `DB_URL`: both get the same value.
///
/// A PHP member gets it only when the URL its `.env` writes does not reach
/// the database member, the server then having no other address. It names
/// the development database whatever a test suite chose, so the terminal
/// runs without it: the shim removes [`fadogen_shim::projects::POD_SERVER_VARIABLES`].
fn pin_database_url(connection: &str, database: &ProjectDatabase, unit: &mut ContainerUnit) {
    let url = rebuild_connection_url(
        database.url_scheme.as_deref().unwrap_or(connection),
        &database.username,
        &database.password,
        database.port,
        Some(&database.database),
        &database.options,
    );
    unit.environment.extend(
        fadogen_shim::projects::POD_SERVER_VARIABLES.map(|name| EnvVar::new(name, url.clone())),
    );
}
