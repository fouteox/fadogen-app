//! Derivation of a project's stateful services from its `.env` file.
//!
//! The `Project` model stores no service list: the `.env` is the source of
//! truth the app itself reads, so the Container mode derives the pod members
//! from the same keys (`DB_CONNECTION`, `CACHE_STORE`, ...). Parsing follows
//! phpdotenv, since that is what the Laravel app will read: its immutable
//! writer only protects variables that existed before the load (the process
//! environment, not modelled here), so a key repeated inside the file is
//! rewritten by the same load and the last occurrence wins.

use std::collections::HashMap;

use crate::domain::services::caddy;
use crate::domain::services::reverb::model::REVERB_PROXY_SUBDOMAIN;
use crate::domain::units::catalog::{
    self, CachePrefixes, DatabaseEngine, SharedEndpoint, SharedReverb,
};

/// The stateful services a project's `.env` asks for. The cache engine is
/// not decided here: the `.env` only ever says `redis`, and the resolution
/// picks Redis or Valkey from the installed native flavour.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DerivedServices {
    pub database: Option<DerivedDatabase>,
    /// The redis-protocol cache the `.env` points at, when any of the
    /// cache-bearing keys says `redis`.
    pub cache: Option<DerivedCache>,
    /// The shared native services the `.env` addresses on the host loopback.
    pub shared: DerivedShared,
}

/// The shared services a project's `.env` points at. Unlike the database and
/// the cache these never become pod members: they stay native in both modes
/// and a pod reaches them on the host gateway (ADR 0025), so what the
/// derivation reports here is which host addresses have to move.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DerivedShared {
    /// Scout drives Typesense and `TYPESENSE_HOST` names the host loopback.
    /// Only that host moves: `TYPESENSE_PORT` already carries the native
    /// port the generation wrote.
    pub typesense: bool,
    /// `AWS_ENDPOINT` on the host loopback, which is the native Garage (or
    /// whatever S3 server the user runs there). Its port and path stand.
    pub s3_endpoint: Option<SharedEndpoint>,
    /// What `REVERB_HOST` says about the shared native Reverb.
    pub reverb: Option<DerivedReverb>,
}

/// How a project's `.env` addresses the shared native Reverb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DerivedReverb {
    /// `REVERB_HOST` names the host the Proxy local serves Reverb on. That
    /// name resolves to nothing inside a pod, which trusts no local CA
    /// either: the member joins Reverb directly instead, on an address only
    /// the resolution knows.
    ProxyHost,
    /// `REVERB_HOST` is already on the host loopback: the project addresses
    /// the native server directly, so the address is settled here and only
    /// the host moves.
    Loopback(SharedReverb),
}

/// Which `.env` key carries a member's port — the one a native switch plan
/// rewrites when the project comes back to an instance listening elsewhere
/// (ADR 0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortKey {
    /// The split key, `DB_PORT` or `REDIS_PORT`.
    Split(&'static str),
    /// A connection URL, under this key: `DB_URL`, `DATABASE_URL` or
    /// `REDIS_URL`. The whole URL is rewritten, its components preserved.
    Url(&'static str),
    /// A Messenger transport DSN. Its path is a stream name and its query
    /// is transport configuration, neither of which this derivation reads:
    /// it cannot be rebuilt without dropping them, so a plan that would
    /// have to move this port warns instead.
    MessengerDsn,
}

/// The database a project's `.env` points at, before the resolution settles
/// the major and the image its pod member carries (ADR 0025).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedDatabase {
    pub engine: DatabaseEngine,
    pub port: u16,
    pub database: String,
    pub username: String,
    pub password: String,
    /// Non-identity query options of `DB_URL` (e.g. `charset`), preserved
    /// into the rebuilt pinned URL of the PHP member.
    pub options: Vec<(String, String)>,
    /// Scheme of the source URL when one was derived: the rebuilt URL must
    /// keep the reader's spelling — Doctrine has no mariadb:// scheme, it
    /// writes mysql:// plus a serverVersion discriminator.
    pub url_scheme: Option<String>,
    /// Which key of the `.env` carries this port.
    pub port_key: PortKey,
}

impl DerivedDatabase {
    /// This connection on `port`, spelled as a URL: the reader's own scheme,
    /// the derived identity, the residual options. Same shape the creation
    /// writes and the PHP member is pinned to, both on 127.0.0.1.
    pub fn connection_url(&self, port: u16) -> String {
        catalog::rebuild_connection_url(
            self.url_scheme
                .as_deref()
                .unwrap_or_else(|| self.engine.connection_name()),
            &self.username,
            &self.password,
            port,
            Some(&self.database),
            &self.options,
        )
    }
}

/// The redis-protocol cache a project's `.env` points at. Neither the engine
/// nor the image is decided here: both come from the major the project uses
/// natively (ADR 0025).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedCache {
    pub port: u16,
    /// ACL username from `REDIS_URL`; empty means the default user.
    pub username: String,
    /// `REDIS_PASSWORD`; empty means no authentication, Laravel's default.
    pub password: String,
    /// Logical database selected by the `REDIS_URL` path.
    pub redis_database: Option<String>,
    /// Non-identity query options of `REDIS_URL`.
    pub options: Vec<(String, String)>,
    /// Which key of the `.env` carries this port.
    pub port_key: PortKey,
    /// The key prefixes this project's keys carry, which a mode switch
    /// copies under and nothing else (ADR 0025).
    pub prefixes: CachePrefixes,
}

impl DerivedCache {
    /// This cache on `port`, spelled as a URL, plus the logical database its
    /// path selects.
    pub fn connection_url(&self, port: u16) -> String {
        catalog::rebuild_connection_url(
            "redis",
            &self.username,
            &self.password,
            port,
            self.redis_database.as_deref(),
            &self.options,
        )
    }
}

/// Which framework's dotenv semantics the text follows. The caller knows
/// the project type; the dialects differ on reference expansion: phpdotenv
/// resolves only `${VAR}` and leaves an undefined reference literal, while
/// symfony/dotenv also expands unbraced `$VAR` and replaces an undefined
/// reference with the empty string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Laravel,
    Symfony,
}

/// Derives the stateful services from the text of a `.env` file.
pub fn derive_services(env: &str, dialect: Dialect) -> DerivedServices {
    let values = parse_env(env, dialect);
    // Laravel's Env::get turns the reserved words into their PHP values
    // after phpdotenv parsing, case-insensitively, quoted or not:
    // null/(null) reads as null — same as an absent key — and
    // empty/(empty) as an empty string. REDIS_PASSWORD=null is the stock
    // laravel .env.example line.
    let get = |key: &str| -> Option<&str> {
        let value = values.get(key)?;
        match value.to_ascii_lowercase().as_str() {
            "null" | "(null)" => None,
            "empty" | "(empty)" => Some(""),
            // The boolean sentinels then hit PHP's string coercion on the
            // PDO boundary: false stringifies to "" and true to "1".
            "false" | "(false)" => Some(""),
            "true" | "(true)" => Some("1"),
            _ => Some(value.as_str()),
        }
    };

    // Laravel's ConfigurationUrlParser: a DB_URL's driver, port, database
    // and credentials override the split keys, and the components it omits
    // keep falling back to them (the merge filters nulls). DATABASE_URL is
    // the fallback spelling: Doctrine's standard for Symfony projects, and
    // what Laravel 10 and earlier read (their config used
    // env('DATABASE_URL')), approximated through the same parser.
    // Only a URL that names a database engine may claim the derivation: a
    // syntactically valid but unrelated DB_URL (an HTTP service, say) must
    // fall through to Doctrine's DATABASE_URL, while a deliberate sqlite://
    // is terminal (no member, no fallback).
    let db_url = [
        ("DB_URL", get("DB_URL")),
        ("DATABASE_URL", get("DATABASE_URL")),
    ]
    .into_iter()
    .filter_map(|(key, value)| Some((key, parse_connection_url(value?)?)))
    .find(|(_, url)| {
        database_engine_from_url(url).is_some()
                // Database drivers Fadogen cannot containerize are terminal:
                // the app deliberately talks to that engine, falling back
                // to another key would derive the wrong member.
                || matches!(
                    url.driver.as_str(),
                    "sqlite" | "sqlite3" | "sqlsrv" | "mssql"
                )
    });
    let db_url_key = db_url.as_ref().map(|(key, _)| *key);
    let db_url = db_url.map(|(_, url)| url);
    let engine = match &db_url {
        Some(url) => database_engine_from_url(url),
        None => match get("DB_CONNECTION") {
            Some("mariadb") => Some(DatabaseEngine::MariaDb),
            Some("mysql") => Some(DatabaseEngine::MySql),
            Some("pgsql") => Some(DatabaseEngine::PostgreSql),
            // SQLite lives in the project tree (bind mounted as is), and an
            // engine Fadogen cannot containerize must not fabricate a member.
            _ => None,
        },
    };
    let database = engine.map(|engine| {
        let default_port = match engine {
            DatabaseEngine::MariaDb | DatabaseEngine::MySql => 3306,
            DatabaseEngine::PostgreSql => 5432,
        };
        let url = db_url.as_ref();
        // The remaining fallbacks are Laravel's own config/database.php
        // defaults: a .env that omits a key still connects natively with
        // them, so the member must match them too.
        DerivedDatabase {
            engine,
            port: url
                .and_then(|u| u.port)
                .unwrap_or_else(|| port_or(get("DB_PORT"), default_port)),
            // Whichever key actually spells the port out: a URL without one
            // falls through to DB_PORT, which is then what a plan rewrites.
            port_key: match (url.and_then(|u| u.port), db_url_key) {
                (Some(_), Some(key)) => PortKey::Url(key),
                _ => PortKey::Split("DB_PORT"),
            },
            database: url
                .and_then(|u| u.database.clone())
                .or_else(|| get("DB_DATABASE").map(str::to_string))
                .unwrap_or_else(|| "laravel".to_string()),
            username: url
                .and_then(|u| u.username.clone())
                .or_else(|| get("DB_USERNAME").map(str::to_string))
                .unwrap_or_else(|| "root".to_string()),
            password: url
                .and_then(|u| u.password.clone())
                .or_else(|| get("DB_PASSWORD").map(str::to_string))
                .unwrap_or_default(),
            options: url.map(|u| u.options.clone()).unwrap_or_default(),
            // The effective driver spelling: a ?driver= override wins over
            // the raw scheme, exactly what the reader will re-resolve.
            url_scheme: url.map(|u| u.driver.clone()),
        }
    });

    // The Laravel stores that put Redis on the project's request path —
    // cache, queue, session and event broadcasting, the pre-11 *_DRIVER
    // spellings included; any of them saying `redis` means the pod needs
    // the cache member.
    let wants_cache = [
        "CACHE_STORE",
        "CACHE_DRIVER",
        "QUEUE_CONNECTION",
        "SESSION_DRIVER",
        "BROADCAST_CONNECTION",
        "BROADCAST_DRIVER",
    ]
    .iter()
    .any(|key| get(key) == Some("redis"))
        // Symfony wires Redis through URLs alone: REDIS_URL (cache,
        // sessions) or a redis Messenger transport DSN — the URL itself is
        // the request for the member.
        || get("REDIS_URL").is_some()
        || messenger_redis_dsn(&get).is_some();
    let cache = wants_cache.then(|| {
        // Same URL-over-split-keys merge for REDIS_URL; the Messenger DSN
        // fills in when REDIS_URL is absent, except its path (a stream
        // name, never a logical database) and its query (transport
        // configuration), both ignored.
        let redis_url = get("REDIS_URL").and_then(parse_connection_url);
        let messenger = messenger_redis_dsn(&get);
        let from_messenger = redis_url.is_none();
        let identity = redis_url.or(messenger);
        let url = identity.as_ref();
        DerivedCache {
            port: url
                .and_then(|u| u.port)
                .unwrap_or_else(|| port_or(get("REDIS_PORT"), 6379)),
            username: url
                .and_then(|u| u.username.clone())
                .or_else(|| get("REDIS_USERNAME").map(str::to_string))
                .filter(|name| name != "default")
                .unwrap_or_default(),
            password: url
                .and_then(|u| u.password.clone())
                .or_else(|| get("REDIS_PASSWORD").map(str::to_string))
                .unwrap_or_default(),
            redis_database: url
                .filter(|_| !from_messenger)
                .and_then(|u| u.database.clone()),
            options: url
                .filter(|_| !from_messenger)
                .map(|u| u.options.clone())
                .unwrap_or_default(),
            port_key: match (url.and_then(|u| u.port), from_messenger) {
                (None, _) => PortKey::Split("REDIS_PORT"),
                (Some(_), false) => PortKey::Url("REDIS_URL"),
                (Some(_), true) => PortKey::MessengerDsn,
            },
            prefixes: cache_prefixes(&values, &get, dialect),
        }
    });

    let shared = DerivedShared {
        // Scout only talks to Typesense when it is the driver, and only a
        // loopback host is the machine's own server: a project indexing on
        // a remote Typesense is reached from the pod as it is.
        typesense: get("SCOUT_DRIVER") == Some("typesense")
            && get("TYPESENSE_HOST").is_some_and(is_loopback_host),
        // An endpoint is the only thing that tells a local S3 from a remote
        // one: a project storing on a real S3 carries one too, and the pod
        // reaches that one exactly as the .env writes it.
        s3_endpoint: get("AWS_ENDPOINT").and_then(loopback_endpoint),
        // The name is composed the way the Caddyfile mounts its block and
        // the generation writes the `.env`, never spelled out here: the
        // three sides drifting apart is what issue #157 was.
        reverb: get("REVERB_HOST").and_then(|host| {
            if host == caddy::shared_service_host(REVERB_PROXY_SUBDOMAIN) {
                Some(DerivedReverb::ProxyHost)
            } else if is_loopback_host(host) {
                // Laravel's own config/broadcasting.php defaults for the
                // client side, so the pinned member reads what the app
                // would have read.
                Some(DerivedReverb::Loopback(SharedReverb {
                    port: port_or(get("REVERB_PORT"), 443),
                    scheme: get("REVERB_SCHEME").unwrap_or("https").to_string(),
                }))
            } else {
                None
            }
        }),
    };

    DerivedServices {
        database,
        cache,
        shared,
    }
}

/// The key prefixes a project's cache keys carry (ADR 0025).
///
/// Only a Laravel project says them. `config/database.php` prefixes the
/// whole Redis connection with `REDIS_PREFIX`, whose default is
/// `Str::slug(APP_NAME).'-database-'` since Laravel 12 and
/// `Str::slug(APP_NAME, '_').'_database_'` before it: the keys on disk
/// carry whichever spelling wrote them, so both are this project's.
/// `config/horizon.php` gives Horizon its own connection under
/// `HORIZON_PREFIX`, whose default is `Str::slug(APP_NAME, '_').'_horizon:'`
/// in every Horizon release — a project without Horizon simply has no key
/// there.
///
/// `CACHE_PREFIX` is NOT one of them: the client prefixes every command
/// with the connection's prefix, so a cache key reads
/// `laravel-database-laravel-cache-…` and the connection prefix already
/// covers it.
///
/// A connection prefix the `.env` empties — a literal empty value, or the
/// `null` sentinel Laravel reads as one — leaves every key of the project
/// at the root of an instance every project shares, queues included, with
/// nothing to tell them apart: none of them crosses then.
fn cache_prefixes<'a>(
    values: &HashMap<String, String>,
    get: &impl Fn(&str) -> Option<&'a str>,
    dialect: Dialect,
) -> CachePrefixes {
    if dialect == Dialect::Symfony {
        return CachePrefixes::Unknown;
    }
    // A key the file does not name at all is what lets its default apply;
    // one it names null or empty is a prefix Laravel leaves off the keys.
    let named = |key: &str| -> Option<String> {
        values.get(key)?;
        Some(get(key).unwrap_or_default().to_string())
    };
    let app_name = named("APP_NAME").unwrap_or_else(|| "laravel".to_string());
    let mut prefixes = match named("REDIS_PREFIX") {
        Some(prefix) if prefix.is_empty() => return CachePrefixes::Unknown,
        Some(prefix) => vec![prefix],
        None => vec![
            format!("{}-database-", slug(&app_name, '-')),
            format!("{}_database_", slug(&app_name, '_')),
        ],
    };
    match named("HORIZON_PREFIX") {
        // Horizon's own keys are then unbounded too, and stay where they
        // are; the connection prefix still bounds everything else.
        Some(prefix) if prefix.is_empty() => {}
        Some(prefix) => prefixes.push(prefix),
        None => prefixes.push(format!("{}_horizon:", slug(&app_name, '_'))),
    }
    CachePrefixes::Known(prefixes)
}

/// Laravel's `Str::slug`, which is what the default prefixes are built
/// from: the value transliterated to ASCII, the other separator folded
/// into this one, `@` spelled out, then everything but letters, numbers,
/// whitespace and the separator dropped from its lowercase form, runs of
/// separator and whitespace collapsed into one, and that trimmed off both
/// ends.
fn slug(value: &str, separator: char) -> String {
    let flip = if separator == '-' { '_' } else { '-' };
    let folded: String = ascii(value)
        .chars()
        .map(|c| if c == flip { separator } else { c })
        .collect();
    let spelled = folded.replace('@', &format!("{separator}at{separator}"));
    let kept: String = spelled
        .to_lowercase()
        .chars()
        .filter(|c| *c == separator || c.is_alphabetic() || c.is_numeric() || c.is_whitespace())
        .collect();
    let mut slug = String::with_capacity(kept.len());
    for c in kept.chars() {
        if c == separator || c.is_whitespace() {
            if !slug.ends_with(separator) {
                slug.push(separator);
            }
        } else {
            slug.push(c);
        }
    }
    slug.trim_matches(separator).to_string()
}

/// The ASCII of a value, as `Str::slug` takes it: the Latin letters of
/// U+00C0 to U+017F spelled out, every other non-ASCII character left for
/// the filter that follows. Laravel transliterates the whole of Unicode
/// there; a name outside these two blocks keeps its letters instead of
/// losing them, and the copy is what tells the developer nothing crossed.
static LATIN_FOLD: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
    /// One entry per code point from U+00C0 to U+017F, in order; `.` is a
    /// code point this table spells out no letter for.
    const LATIN: &str = "\
        A A A A A A AE C E E E E I I I I D N O O O O O . O U U U U Y TH ss \
        a a a a a a ae c e e e e i i i i d n o o o o o . o u u u u y th y \
        A a A a A a C c C c C c C c D d D d E e E e E e E e E e G g G g \
        G g G g H h H h I i I i I i I i I i IJ ij J j K k k L l L l L l L \
        l L l N n N n N n n N n O o O o O o OE oe R r R r R r S s S s S s \
        S s T t T t T t U u U u U u U u U u U u W w Y y Y Z z Z z Z z s";
    LATIN.split_whitespace().collect()
});

fn ascii(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            u32::from(c)
                .checked_sub(0xC0)
                .and_then(|offset| LATIN_FOLD.get(offset as usize))
                .filter(|folded| **folded != ".")
                .map_or_else(|| c.to_string(), |folded| (*folded).to_string())
        })
        .collect()
}

/// A URL the `.env` points at the host loopback, split for the pod to
/// re-address on the gateway. `None` for anything else: another host is
/// reached from the pod as it is, and a malformed URL is left alone rather
/// than pinned to a guess.
fn loopback_endpoint(raw: &str) -> Option<SharedEndpoint> {
    let (scheme, rest) = raw.trim().split_once("://")?;
    let (authority, path) = match rest.find('/') {
        Some(start) => (&rest[..start], &rest[start..]),
        None => (rest, ""),
    };
    let (host, port) = split_host_port(authority)?;
    is_loopback_host(host).then(|| SharedEndpoint {
        scheme: scheme.to_ascii_lowercase(),
        port,
        path: path.to_string(),
    })
}

/// The host and port of a URL authority, the bracketed IPv6 form included.
/// `None` when a port is present but unreadable: dropping it would silently
/// re-address the pod to the scheme's default port.
fn split_host_port(authority: &str) -> Option<(&str, Option<u16>)> {
    if authority.starts_with('[')
        && let Some(close) = authority.find(']')
    {
        let (host, rest) = authority.split_at(close + 1);
        return match rest.strip_prefix(':') {
            Some(port) => Some((host, Some(port.parse().ok()?))),
            None => Some((host, None)),
        };
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => Some((host, Some(port.parse().ok()?))),
        None => Some((authority, None)),
    }
}

/// Whether a host names the machine's own loopback, the addresses the host
/// gateway takes over inside a pod (ADR 0025): a pod's own loopback is the
/// pod, never the host.
fn is_loopback_host(host: &str) -> bool {
    let host = host.trim();
    // An IPv6 literal travels bracketed in a URL authority.
    let host = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(host);
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// The raw value of one key in a dotenv text, through the same parser as
/// the derivation (last occurrence wins, quotes and references resolved).
pub fn lookup(env: &str, key: &str, dialect: Dialect) -> Option<String> {
    parse_env(env, dialect).get(key).cloned()
}

/// Symfony Messenger's transport DSN when it targets Redis.
fn messenger_redis_dsn<'a>(get: &impl Fn(&str) -> Option<&'a str>) -> Option<ConnectionUrl> {
    get("MESSENGER_TRANSPORT_DSN")
        .and_then(parse_connection_url)
        .filter(|url| matches!(url.driver.as_str(), "redis" | "rediss"))
}

/// The container engine a connection URL names, through the parser's driver
/// aliases (mysql2 is the RDS spelling). Doctrine spells MariaDB as mysql://
/// plus a serverVersion option naming mariadb (either spelling —
/// mariadb-11.8 or 10.11.2-MariaDB): the member must run MariaDB or
/// migrations diverge from what the preserved option makes Doctrine
/// generate.
fn database_engine_from_url(url: &ConnectionUrl) -> Option<DatabaseEngine> {
    match url.driver.as_str() {
        "mysql" | "mysql2" => {
            let mariadb = url.options.iter().any(|(key, value)| {
                key == "serverVersion" && value.to_ascii_lowercase().contains("mariadb")
            });
            Some(if mariadb {
                DatabaseEngine::MariaDb
            } else {
                DatabaseEngine::MySql
            })
        }
        "mariadb" => Some(DatabaseEngine::MariaDb),
        "pgsql" | "postgres" | "postgresql" => Some(DatabaseEngine::PostgreSql),
        _ => None,
    }
}

fn port_or(value: Option<&str>, default: u16) -> u16 {
    value.and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// A connection URL as Laravel's ConfigurationUrlParser reads it (PHP's
/// `parse_url` then `rawurldecode` on every component). Components the URL
/// omits stay `None`, so the split `DB_*`/`REDIS_*` keys keep filling them —
/// exactly the parser's null-filtered merge. The host is ignored: inside the
/// pod every member is 127.0.0.1.
struct ConnectionUrl {
    /// Query `driver` when present, the URL scheme otherwise: the query is
    /// merged last by the parser, so it outranks the component. Also the
    /// spelling the rebuilt pinned URL carries — what the reader will
    /// re-resolve (Doctrine has no mariadb:// scheme, its MariaDB stays
    /// mysql:// plus serverVersion).
    driver: String,
    username: Option<String>,
    password: Option<String>,
    port: Option<u16>,
    database: Option<String>,
    /// Query options beyond the identity keys, in document order (a
    /// repeated key keeps its last value, like parse_str). Laravel applies
    /// them to the connection, so the normalization must carry them.
    options: Vec<(String, String)>,
}

fn parse_connection_url(raw: &str) -> Option<ConnectionUrl> {
    let (scheme, rest) = raw.split_once("://")?;
    let rest = rest.split('#').next().unwrap_or(rest);
    let (rest, query) = match rest.split_once('?') {
        Some((rest, query)) => (rest, Some(query)),
        None => (rest, None),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => (rest, ""),
    };
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => (Some(userinfo), hostport),
        None => (None, authority),
    };
    // A present-but-empty user (redis://:secret@h) is the default user and
    // must override a split username on the merge, exactly parse_url's
    // present empty component — only an absent userinfo yields None.
    let (username, password) = match userinfo {
        None => (None, None),
        Some(info) => match info.split_once(':') {
            Some((user, password)) => (Some(percent_decode(user)), Some(percent_decode(password))),
            None => (Some(percent_decode(info)), None),
        },
    };
    // The port follows the last colon of the authority, outside IPv6
    // brackets.
    let port_text = match hostport.rfind(']') {
        Some(end) => hostport[end + 1..].strip_prefix(':'),
        None => hostport.rsplit_once(':').map(|(_, port)| port),
    };
    let database = path.split('/').next().filter(|s| !s.is_empty());
    // ConfigurationUrlParser merges the query string (parse_str) LAST —
    // array_merge($config, primary, query) — so a query option outranks
    // the URL component it duplicates, and both outrank the split keys.
    let mut query_pairs: Vec<(String, String)> = Vec::new();
    for pair in query
        .unwrap_or_default()
        .split('&')
        .filter(|p| !p.is_empty())
    {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let (key, value) = (query_decode(key), query_decode(value));
        match query_pairs
            .iter_mut()
            .find(|(existing, _)| *existing == key)
        {
            Some(entry) => entry.1 = value,
            None => query_pairs.push((key, value)),
        }
    }
    let take = |key: &str| {
        query_pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    };
    // Identity keys are absorbed into the derived fields; the topology
    // keys are consumed too — preserved, a residual ?host= or ?unix_socket=
    // would override the rebuilt loopback URL on Laravel's query-last
    // merge.
    const CONSUMED_KEYS: [&str; 7] = [
        "driver",
        "host",
        "port",
        "username",
        "password",
        "database",
        "unix_socket",
    ];
    let options: Vec<(String, String)> = query_pairs
        .iter()
        .filter(|(key, _)| !CONSUMED_KEYS.contains(&key.as_str()))
        .cloned()
        .collect();
    Some(ConnectionUrl {
        driver: take("driver").unwrap_or_else(|| scheme.to_ascii_lowercase()),
        username: take("username").or(username),
        password: take("password").or(password),
        port: take("port")
            .and_then(|p| p.parse().ok())
            .or_else(|| port_text.and_then(|p| p.parse().ok())),
        database: take("database").or_else(|| database.map(percent_decode)),
        options,
    })
}

/// `parse_str`: in a query string `+` reads as a space, then `%XX` decodes.
fn query_decode(component: &str) -> String {
    percent_decode(&component.replace('+', " "))
}

/// `rawurldecode`: every `%XX` becomes its byte, everything else passes
/// through (an invalid sequence stays literal, like PHP).
fn percent_decode(component: &str) -> String {
    let bytes = component.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(i + 1).and_then(|b| (*b as char).to_digit(16)),
                bytes.get(i + 2).and_then(|b| (*b as char).to_digit(16)),
            )
        {
            out.push((high * 16 + low) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Minimal dotenv parsing, matching how phpdotenv reads the same file:
/// `KEY=VALUE` lines, optional `export ` prefix, full-line `#` comments,
/// and the last occurrence of a repeated key winning (the immutable writer
/// only protects the pre-load environment). Values follow phpdotenv's
/// `EntryParser` boundaries and resolve `${name}` references — see
/// [`parse_value`].
fn parse_env(env: &str, dialect: Dialect) -> HashMap<String, String> {
    let mut values = HashMap::new();
    let mut lines = env.lines();
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        // phpdotenv accepts quoted values spanning physical lines: as long
        // as the opening quote is unterminated, the next line belongs to
        // the value.
        let mut value = value.to_string();
        while quoted_value_is_unterminated(&value) {
            let Some(next) = lines.next() else { break };
            value.push('\n');
            value.push_str(next);
        }
        let value = parse_value(&value, &values, dialect);
        values.insert(key.to_string(), value);
    }
    values
}

/// Whether `raw` opens a quote it never closes, so the value continues on
/// the next physical line. Double quotes honour the `\"`/`\\` escapes.
fn quoted_value_is_unterminated(raw: &str) -> bool {
    let raw = raw.trim_start();
    if let Some(rest) = raw.strip_prefix('\'') {
        return !rest.contains('\'');
    }
    let Some(rest) = raw.strip_prefix('"') else {
        return false;
    };
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return false,
            '\\' => {
                let _ = chars.next();
            }
            _ => {}
        }
    }
    true
}

/// One value as phpdotenv's `EntryParser` state machine reads it. A quoted
/// value ends at its closing quote (a `#` inside belongs to the value, an
/// inline comment after it is dropped); an unquoted value ends at the first
/// `#`, spaced or not; double quotes unescape `\"`, `\\`, `\$` and
/// `\f \n \r \t \v`; single quotes are verbatim. `${name}` references
/// resolve against the keys already defined above (phpdotenv's Resolver,
/// strictly top-down) in unquoted and double-quoted values, never in single
/// quotes. Where phpdotenv rejects the whole file (unterminated quote,
/// unknown escape) — a `.env` the app itself could not load — the tail is
/// kept literally instead.
fn parse_value(raw: &str, defined: &HashMap<String, String>, dialect: Dialect) -> String {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix('\'') {
        return match rest.find('\'') {
            Some(end) => rest[..end].to_string(),
            None => rest.to_string(),
        };
    }
    if let Some(rest) = raw.strip_prefix('"') {
        return parse_double_quoted(rest, defined, dialect);
    }
    let unquoted = raw
        .split_once('#')
        .map_or(raw, |(before, _)| before)
        .trim_end();
    let chars: Vec<char> = unquoted.chars().collect();
    let mut out = String::with_capacity(unquoted.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' {
            i = push_reference(&chars, i, defined, &mut out, dialect);
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// The double-quoted branch of [`parse_value`]: escapes and references.
fn parse_double_quoted(rest: &str, defined: &HashMap<String, String>, dialect: Dialect) -> String {
    let chars: Vec<char> = rest.chars().collect();
    let mut out = String::with_capacity(rest.len());
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '"' => break,
            '\\' => {
                // An escaped dollar lands here, so it can never start a
                // reference below.
                match chars.get(i + 1) {
                    Some(&escaped @ ('"' | '\\' | '$')) => out.push(escaped),
                    Some('f') => out.push('\u{000C}'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('v') => out.push('\u{000B}'),
                    Some(&other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
                i += 2;
            }
            '$' => i = push_reference(&chars, i, defined, &mut out, dialect),
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Starting at the `$` at `chars[at]`, appends the resolved `${name}`
/// reference and returns the next index. An incomplete pattern falls back to
/// a literal `$`, and an undefined name keeps the whole reference literal —
/// both exactly phpdotenv's Resolver.
fn push_reference(
    chars: &[char],
    at: usize,
    defined: &HashMap<String, String>,
    out: &mut String,
    dialect: Dialect,
) -> usize {
    if chars.get(at + 1) != Some(&'{') {
        // Unbraced $VAR: symfony/dotenv expands it ([A-Za-z_][A-Za-z0-9_]*,
        // an undefined reference becoming the empty string); phpdotenv
        // leaves it literal.
        if dialect == Dialect::Symfony
            && chars
                .get(at + 1)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == '_')
        {
            let mut end = at + 1;
            while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
            let name: String = chars[at + 1..end].iter().collect();
            out.push_str(defined.get(&name).map(String::as_str).unwrap_or_default());
            return end;
        }
        out.push('$');
        return at + 1;
    }
    let mut end = at + 2;
    while end < chars.len()
        && (chars[end].is_ascii_alphanumeric() || chars[end] == '_' || chars[end] == '.')
    {
        end += 1;
    }
    if end == at + 2 || chars.get(end) != Some(&'}') {
        out.push('$');
        return at + 1;
    }
    let name: String = chars[at + 2..end].iter().collect();
    match (defined.get(&name), dialect) {
        (Some(value), _) => out.push_str(value),
        // symfony/dotenv resolves an undefined ${VAR} to the empty string;
        // phpdotenv keeps it literal.
        (None, Dialect::Symfony) => {}
        (None, Dialect::Laravel) => {
            out.push_str("${");
            out.push_str(&name);
            out.push('}');
        }
    }
    end + 1
}

#[cfg(test)]
mod tests {
    use super::*;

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
                port_key: PortKey::Split("DB_PORT"),
            })
        );
        assert_eq!(derived.cache, None);
    }

    #[test]
    fn every_engine_spelling_of_db_connection_maps_to_its_engine() {
        for (connection, engine) in [
            ("mariadb", DatabaseEngine::MariaDb),
            ("mysql", DatabaseEngine::MySql),
            ("pgsql", DatabaseEngine::PostgreSql),
        ] {
            let derived =
                derive_services(&format!("DB_CONNECTION={connection}\n"), Dialect::Laravel);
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
    fn quoted_values_are_unquoted_like_phpdotenv_reads_them() {
        let env = "DB_CONNECTION=\"mariadb\"\nDB_PASSWORD='p w'\nDB_DATABASE=\"my app\"\n";
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.password, "p w");
        assert_eq!(database.database, "my app");
    }

    #[test]
    fn a_quoted_value_keeps_its_hash_and_drops_a_trailing_comment() {
        // phpdotenv ends a quoted value at its closing quote: an inline
        // comment after it is dropped, and a hash inside the quotes belongs
        // to the value. The unquoting must run on the same boundaries, or
        // the container credential silently diverges from what the app reads.
        let env = "\
DB_CONNECTION=\"mariadb\" # the engine
DB_PASSWORD=\"s3cret\" # my password
DB_DATABASE=\"my #1 app\"
";
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.engine, DatabaseEngine::MariaDb);
        assert_eq!(database.password, "s3cret");
        assert_eq!(database.database, "my #1 app");
    }

    #[test]
    fn an_unquoted_value_ends_at_the_first_hash_even_unspaced() {
        // phpdotenv's unquoted state enters the comment on any `#` token,
        // spaced or not.
        let env = "DB_CONNECTION=mariadb\nDB_DATABASE=myapp#prod\n";
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.database, "myapp");
    }

    #[test]
    fn double_quoted_escapes_are_processed_like_phpdotenv() {
        // phpdotenv unescapes \" \\ \$ and \f \n \r \t \v inside double
        // quotes; single quotes are verbatim. The app reads pa"ss, so the
        // container must be created with pa"ss too.
        let env = "\
DB_CONNECTION=mariadb
DB_PASSWORD=\"pa\\\"ss\"
DB_DATABASE=\"a\\\\b\"
DB_USERNAME='a\\b'
";
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.password, "pa\"ss");
        assert_eq!(database.database, "a\\b");
        assert_eq!(database.username, "a\\b");
    }

    #[test]
    fn nested_references_resolve_like_phpdotenv() {
        // ${name} resolves against the keys already defined above it
        // (sequential, first-wins), in unquoted and double-quoted values;
        // single quotes are verbatim — exactly phpdotenv's Resolver, which
        // Laravel runs before connecting.
        let env = "\
DB_SECRET=hunter2
DB_CONNECTION=mariadb
DB_PASSWORD=\"${DB_SECRET}\"
DB_DATABASE=${DB_SECRET}_db
DB_USERNAME='${DB_SECRET}'
";
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.password, "hunter2");
        assert_eq!(database.database, "hunter2_db");
        assert_eq!(database.username, "${DB_SECRET}");
    }

    #[test]
    fn an_undefined_or_later_reference_stays_literal() {
        // phpdotenv's Resolver leaves an unresolvable ${name} as is, and the
        // immutable repository resolves strictly top-down: a reference to a
        // key defined later is undefined at resolution time.
        let env = "DB_CONNECTION=mariadb\nDB_PASSWORD=${LATER}\nLATER=x\n";
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.password, "${LATER}");
    }

    #[test]
    fn an_escaped_dollar_is_never_resolved() {
        // \$ in a double-quoted value is a literal dollar (phpdotenv's
        // escape state emits it unmarked), so the sequence it starts must
        // not be treated as a reference.
        let env = "DB_SECRET=hunter2\nDB_CONNECTION=mariadb\nDB_PASSWORD=\"\\${DB_SECRET}\"\n";
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.password, "${DB_SECRET}");
    }

    #[test]
    fn laravel_null_and_empty_sentinels_are_normalized() {
        // Laravel's Env::get turns the reserved words into their PHP values
        // after phpdotenv parsing, case-insensitively, quoted or not:
        // null/(null) reads as null (no AUTH sent, engine defaults), and
        // empty/(empty) as an empty string. REDIS_PASSWORD=null is the
        // stock laravel .env.example line: it must not become
        // `--requirepass null`.
        let derived = derive_services(
            "SESSION_DRIVER=redis\nREDIS_PASSWORD=null\n",
            Dialect::Laravel,
        );
        assert_eq!(derived.cache.expect("cache derived").password, "");

        let derived = derive_services(
            "SESSION_DRIVER=redis\nREDIS_PASSWORD=\"Null\"\n",
            Dialect::Laravel,
        );
        assert_eq!(derived.cache.expect("cache derived").password, "");

        let env =
            "DB_CONNECTION=mariadb\nDB_PASSWORD=(null)\nDB_DATABASE=empty\nDB_USERNAME=NULL\n";
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.password, "");
        assert_eq!(database.database, "");
        // A null username falls back to the Laravel default, like an absent
        // key.
        assert_eq!(database.username, "root");
    }

    #[test]
    fn laravel_boolean_sentinels_read_as_their_string_coercion() {
        // Env::get also converts true/(true) and false/(false); PHP then
        // string-coerces the boolean on the PDO boundary: false becomes ""
        // and true becomes "1". The container must be bootstrapped with
        // what the app will actually send.
        let env = "DB_CONNECTION=mariadb\nDB_PASSWORD=false\n";
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.password, "");

        let env = "DB_CONNECTION=mariadb\nDB_PASSWORD=\"(True)\"\n";
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.password, "1");
    }

    #[test]
    fn a_quoted_value_spanning_physical_lines_is_read_whole() {
        // phpdotenv accepts quoted values across physical lines; a
        // line-by-line split would truncate the credential and initialize
        // the database with a different password than the app reads.
        let env = "\
DB_CONNECTION=mariadb
DB_PASSWORD=\"line1
line2\"
DB_DATABASE=myapp
";
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.password, "line1\nline2");
        // The keys after the multiline value still parse.
        assert_eq!(database.database, "myapp");
    }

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
        let env =
            "SESSION_DRIVER=redis\nREDIS_URL=redis://:secret@127.0.0.1:6380\nREDIS_PORT=6379\n";
        let cache = derive_services(env, Dialect::Laravel)
            .cache
            .expect("cache derived");
        assert_eq!(cache.port, 6380);
        assert_eq!(cache.password, "secret");

        // Components the URL omits keep the split keys.
        let env = "SESSION_DRIVER=redis\nREDIS_URL=redis://127.0.0.1\nREDIS_PORT=6380\nREDIS_PASSWORD=pw\n";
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

        let env =
            "SESSION_DRIVER=redis\nREDIS_URL=redis://urluser:pw@127.0.0.1\nREDIS_USERNAME=app\n";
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
    fn a_laravel_project_naming_no_prefix_carries_the_defaults_of_its_app_name() {
        // config/database.php prefixes the whole Redis connection with
        // `Str::slug(APP_NAME).'-database-'`, and config/horizon.php gives
        // Horizon's own connection `Str::slug(APP_NAME, '_').'_horizon:'`.
        // Laravel 12 moved the connection's separator from `_` to `-`, and
        // the keys on disk carry whichever spelling the version that wrote
        // them used: both are this project's.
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
    fn a_laravel_project_naming_its_own_prefixes_carries_those() {
        // A prefix the `.env` spells out replaces the default it overrides,
        // and only that one: the other keys keep deriving from APP_NAME.
        let env = "APP_NAME=Shop\nCACHE_STORE=redis\nREDIS_PREFIX=shop:\n";
        let cache = derive_services(env, Dialect::Laravel)
            .cache
            .expect("cache derived");
        assert_eq!(
            cache.prefixes,
            CachePrefixes::Known(vec!["shop:".into(), "shop_horizon:".into()])
        );

        let env = "APP_NAME=Shop\nCACHE_STORE=redis\nHORIZON_PREFIX=jobs:\n";
        let cache = derive_services(env, Dialect::Laravel)
            .cache
            .expect("cache derived");
        assert_eq!(
            cache.prefixes,
            CachePrefixes::Known(vec![
                "shop-database-".into(),
                "shop_database_".into(),
                "jobs:".into(),
            ])
        );
    }

    #[test]
    fn a_cache_prefix_of_its_own_stays_under_the_connection_prefix() {
        // The cache store's own prefix is not a key prefix: phpredis
        // prefixes every command with the connection's, so a cache key
        // reads `laravel-database-shop-cache-…` and the connection prefix
        // already covers it.
        let env = "APP_NAME=Laravel\nCACHE_STORE=redis\nCACHE_PREFIX=shop-cache-\n";
        let cache = derive_services(env, Dialect::Laravel)
            .cache
            .expect("cache derived");
        assert_eq!(
            cache.prefixes,
            CachePrefixes::Known(vec![
                "laravel-database-".into(),
                "laravel_database_".into(),
                "laravel_horizon:".into(),
            ])
        );
    }

    #[test]
    fn a_connection_prefix_emptied_on_purpose_leaves_no_boundary() {
        // Every key of the project then sits at the root of an instance two
        // modes share with every other project: nothing tells them apart,
        // so the switch carries none of them.
        let env = "APP_NAME=Laravel\nCACHE_STORE=redis\nREDIS_PREFIX=\n";
        let cache = derive_services(env, Dialect::Laravel)
            .cache
            .expect("cache derived");
        assert_eq!(cache.prefixes, CachePrefixes::Unknown);
    }

    #[test]
    fn the_transliteration_table_spans_both_latin_blocks() {
        // One entry per code point of U+00C0 to U+017F: a table that
        // drifted by one would silently spell every later letter as its
        // neighbour, and the prefixes derived from an accented APP_NAME
        // would match no key at all.
        assert_eq!(LATIN_FOLD.len(), 0x180 - 0xC0);
        assert_eq!(slug("Łódź Ström & Œuf", '_'), "lodz_strom_oeuf");
        assert_eq!(slug("Crème @ Brûlée", '-'), "creme-at-brulee");
        // A block the table does not cover keeps its letters, which
        // Laravel's own transliteration would have spelled out.
        assert_eq!(slug("Привет", '-'), "привет");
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

    #[test]
    fn symfony_resolves_unbraced_references_laravel_does_not() {
        // symfony/dotenv expands both $VAR and ${VAR}; phpdotenv only the
        // braced form. The dialect comes from the caller, which knows the
        // framework.
        let env = "DB_SCHEME=pgsql\nDATABASE_URL=\"$DB_SCHEME://root@127.0.0.1:5433/app\"\n";
        let database = derive_services(env, Dialect::Symfony)
            .database
            .expect("database derived");
        assert_eq!(database.engine, DatabaseEngine::PostgreSql);
        assert_eq!(database.port, 5433);

        let env = "X=pgsql\nDB_PASSWORD=\"a$Xb\"\nDB_CONNECTION=mariadb\n";
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.password, "a$Xb");
    }

    #[test]
    fn the_last_occurrence_of_a_key_wins() {
        // phpdotenv's ImmutableWriter only protects variables that existed
        // before the load (the process environment): a key repeated inside
        // the same file is rewritten by the same load, so the later entry
        // is the one the app reads.
        let env = "DB_CONNECTION=mariadb\nDB_CONNECTION=pgsql\n";
        assert_eq!(
            derive_services(env, Dialect::Laravel)
                .database
                .expect("database")
                .engine,
            DatabaseEngine::PostgreSql
        );
    }

    #[test]
    fn comments_export_prefixes_and_inline_comments_are_handled() {
        let env = "\
# database block
export DB_CONNECTION=mariadb
DB_DATABASE=myapp # the main schema
";
        let database = derive_services(env, Dialect::Laravel)
            .database
            .expect("database derived");
        assert_eq!(database.engine, DatabaseEngine::MariaDb);
        assert_eq!(database.database, "myapp");
    }

    #[test]
    fn a_fadogen_generated_scout_env_derives_the_native_typesense() {
        // The exact keys `scout_env_values` writes for a Scout project.
        let env = "\
SCOUT_DRIVER=typesense
SCOUT_QUEUE=false
TYPESENSE_API_KEY=fadogen-local-key
TYPESENSE_HOST=127.0.0.1
TYPESENSE_PORT=8108
TYPESENSE_PROTOCOL=http
";
        assert!(derive_services(env, Dialect::Laravel).shared.typesense);
    }

    #[test]
    fn a_fadogen_generated_s3_env_derives_the_native_garage() {
        // The exact keys `s3_env_values` writes: the endpoint is the native
        // Garage on loopback, addressed path-style since Garage declares no
        // root_domain.
        let env = "\
FILESYSTEM_DISK=s3
AWS_ACCESS_KEY_ID=GKfadogen
AWS_SECRET_ACCESS_KEY=fadogensecret
AWS_DEFAULT_REGION=garage
AWS_BUCKET=myapp
AWS_ENDPOINT=http://127.0.0.1:3900
AWS_USE_PATH_STYLE_ENDPOINT=true
";
        assert_eq!(
            derive_services(env, Dialect::Laravel).shared.s3_endpoint,
            Some(SharedEndpoint {
                scheme: "http".into(),
                port: Some(3900),
                path: String::new(),
            })
        );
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
    fn a_remote_or_unused_typesense_is_left_to_the_env() {
        // Scout only talks to Typesense when it is the driver, and a
        // project indexing on a remote one is reached from the pod as it is.
        for env in [
            "SCOUT_DRIVER=typesense\nTYPESENSE_HOST=search.example.com\n",
            "SCOUT_DRIVER=database\nTYPESENSE_HOST=127.0.0.1\n",
            "TYPESENSE_HOST=127.0.0.1\n",
        ] {
            assert!(
                !derive_services(env, Dialect::Laravel).shared.typesense,
                "{env}"
            );
        }
    }

    #[test]
    fn a_fadogen_generated_reverb_env_derives_the_proxied_native_reverb() {
        // The exact keys `reverb_env_values` writes: the address is the
        // Proxy local's, the one name a browser can open a TLS WebSocket
        // on. From inside a pod it resolves to nothing.
        let env = "\
BROADCAST_CONNECTION=reverb
REVERB_APP_ID=1001
REVERB_APP_KEY=laravel-fadogen
REVERB_APP_SECRET=secret
REVERB_HOST=reverb.dev.localhost
REVERB_PORT=443
REVERB_SCHEME=https
";
        assert_eq!(
            derive_services(env, Dialect::Laravel).shared.reverb,
            Some(DerivedReverb::ProxyHost)
        );
    }

    #[test]
    fn a_reverb_host_on_the_loopback_keeps_the_env_port_and_scheme() {
        // A project Fadogen did not generate can address the native Reverb
        // straight on its port: only the host moves.
        let env = "REVERB_HOST=127.0.0.1\nREVERB_PORT=8080\nREVERB_SCHEME=http\n";
        assert_eq!(
            derive_services(env, Dialect::Laravel).shared.reverb,
            Some(DerivedReverb::Loopback(SharedReverb {
                port: 8080,
                scheme: "http".into(),
            }))
        );
        // Laravel's own config/broadcasting.php defaults when the keys are
        // omitted, so the pinned member matches what the app would read.
        assert_eq!(
            derive_services("REVERB_HOST=localhost\n", Dialect::Laravel)
                .shared
                .reverb,
            Some(DerivedReverb::Loopback(SharedReverb {
                port: 443,
                scheme: "https".into(),
            }))
        );
    }

    #[test]
    fn a_reverb_host_elsewhere_is_left_to_the_env() {
        // A project broadcasting through a Reverb of its own, or through
        // Pusher, is reached from the pod as the .env writes it.
        let env = "REVERB_HOST=ws.example.com\nREVERB_PORT=443\n";
        assert_eq!(derive_services(env, Dialect::Laravel).shared.reverb, None);
        assert_eq!(
            derive_services("BROADCAST_CONNECTION=log\n", Dialect::Laravel)
                .shared
                .reverb,
            None
        );
    }

    #[test]
    fn an_s3_endpoint_off_the_loopback_is_left_to_the_env() {
        // A project storing on a real S3 carries an endpoint too: the pod
        // reaches it exactly as the .env writes it.
        let env = "AWS_ENDPOINT=https://s3.eu-west-3.amazonaws.com\n";
        assert_eq!(
            derive_services(env, Dialect::Laravel).shared.s3_endpoint,
            None
        );
    }
}
