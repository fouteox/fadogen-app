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
use crate::domain::services::mode::cache_prefixes;
use crate::domain::services::reverb::model::REVERB_PROXY_SUBDOMAIN;
use crate::domain::units::catalog::{
    self, CachePrefixes, DatabaseEngine, SharedEndpoint, SharedReverb,
};

mod cache;
mod connection;
mod database;
mod dotenv;
mod shared;
use connection::{ConnectionUrl, parse_connection_url};
pub(crate) use dotenv::checked_env;
pub use dotenv::lookup;
use dotenv::parse_env;
pub(crate) use shared::is_loopback_host;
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

/// The shared services a project's `.env` points at. They stay native in
/// both modes and a pod reaches them on the host gateway (ADR 0025), so what
/// the derivation reports here is which host addresses have to move. Where
/// the platform has no native build of Typesense or Garage the pod carries
/// the service itself, and the derivation also reports what that member is
/// started with.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DerivedShared {
    /// Scout drives Typesense and `TYPESENSE_HOST` names the host loopback.
    /// Only that host moves: `TYPESENSE_PORT` already carries the native
    /// port the generation wrote.
    pub typesense: bool,
    /// `TYPESENSE_PORT` when [`Self::typesense`] holds, Scout's own default
    /// when the `.env` names none: the port a Typesense member listens on.
    pub typesense_port: Option<u16>,
    /// `AWS_BUCKET` when [`Self::s3_endpoint`] holds: the bucket a Garage
    /// member is initialized with.
    pub s3_bucket: Option<String>,
    /// Whether `TYPESENSE_API_KEY` is the key every Fadogen Typesense is
    /// started with: the local server is then Fadogen's, and not one the
    /// developer runs on the loopback under a key of their own.
    pub typesense_managed: bool,
    /// Whether `AWS_ACCESS_KEY_ID` is the key every Fadogen Garage imports,
    /// which tells it from a MinIO the developer runs on the loopback.
    pub s3_managed: bool,
    /// `AWS_ENDPOINT` on the host loopback, which is the native Garage (or
    /// whatever S3 server the user runs there). Its port and path stand.
    pub s3_endpoint: Option<SharedEndpoint>,
    /// What `REVERB_HOST` says about the shared native Reverb.
    pub reverb: Option<DerivedReverb>,
}

impl DerivedShared {
    /// Whether the project indexes on Fadogen's own Typesense, the only one
    /// a pod may carry as a member (ADR 0025): a local server under another
    /// key is the developer's, reached on the gateway as the `.env` writes
    /// it, and a member under Fadogen's key would refuse its client.
    pub fn uses_fadogen_typesense(&self) -> bool {
        self.typesense && self.typesense_managed
    }

    /// Whether the project stores on Fadogen's own Garage, likewise.
    pub fn uses_fadogen_garage(&self) -> bool {
        self.s3_endpoint.is_some() && self.s3_managed
    }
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

/// Which `.env` key carries a member's port, the one a native switch plan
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
    /// keep the reader's spelling, Doctrine has no mariadb:// scheme, it
    /// writes mysql:// plus a serverVersion discriminator.
    pub url_scheme: Option<String>,
    /// Whether the `.env` connects through a URL that does not reach the
    /// member as written: a foreign host, or a Unix socket.
    pub foreign_url: bool,
    /// Which key of the `.env` carries this port.
    pub port_key: PortKey,
    /// The Laravel connection `DB_CONNECTION` names, which names the schema
    /// dump `migrate` loads (issue #153). `None` for a Symfony project, and
    /// for a `.env` that names no connection.
    pub schema_connection: Option<String>,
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
    derive_from_values(parse_env(env, dialect), dialect)
}

/// Both compiled skeletons take their connection from DATABASE_URL. PHP
/// split keys and DB_URL must not override that identity or its defaults.
pub fn derive_compiled_services(env: &str) -> DerivedServices {
    let mut values = parse_env(env, Dialect::Laravel);
    values.retain(|key, _| {
        !key.starts_with("DB_")
            && !matches!(
                key.as_str(),
                "REDIS_PORT" | "REDIS_PASSWORD" | "REDIS_USERNAME"
            )
    });
    let redis_url = values.contains_key("REDIS_URL");
    let mut services = derive_from_values(values, Dialect::Laravel);
    // These servers read URLs even when the starter omitted the default
    // port. A native switch must move the URL itself in that case.
    if let Some(database) = &mut services.database {
        database.port_key = PortKey::Url("DATABASE_URL");
    }
    if let Some(cache) = &mut services.cache {
        if redis_url {
            cache.port_key = PortKey::Url("REDIS_URL");
        }
        // PHP prefix conventions cannot identify these projects' keys.
        cache.prefixes = CachePrefixes::Unknown;
    }
    services
}

fn derive_from_values(values: HashMap<String, String>, dialect: Dialect) -> DerivedServices {
    // Laravel's Env::get turns the reserved words into their PHP values
    // after phpdotenv parsing, case-insensitively, quoted or not:
    // null/(null) reads as null, same as an absent key, and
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

    DerivedServices {
        database: database::derive(get, dialect),
        cache: cache::derive(get, dialect, &values),
        shared: shared::derive(get),
    }
}
fn port_or(value: Option<&str>, default: u16) -> u16 {
    value.and_then(|v| v.parse().ok()).unwrap_or(default)
}

#[cfg(test)]
mod tests;
