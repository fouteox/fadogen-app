//! The Units Fadogen delivers: the static catalog (the `fadogen` network) and
//! the dynamic per-project catalog (one pod, its FrankenPHP container, and
//! the stateful members, database and cache, with their named volumes).
//!
//! Definitions only; depositing and starting them is the orchestration's job.

use super::model::{
    ContainerUnit, ContainerUser, EnvVar, InstallTarget, MountRelabel, NetworkUnit, PinnedImage,
    PodNetwork, PodUnit, PodmanSecret, PublishedPort, RestartPolicy, SecretMount, Unit,
    VolumeMount, VolumeUnit,
};
use super::quadlet::Quadlet;
use crate::domain::services::mailpit::MAILPIT_SMTP_PORT;
use crate::domain::services::php::model::PhpConfig;

/// Name of the network Unit every Fadogen container joins.
pub const FADOGEN_NETWORK_UNIT: &str = "fadogen";

/// serversideup/php, the base image of every project's application container
/// (ADR 0014, FrankenPHP variant in classic mode).
pub const FRANKENPHP_IMAGE_REPOSITORY: &str = "docker.io/serversideup/php";

/// PHP minor version to FrankenPHP image tag, bumped by Fadogen releases
/// (ADR 0015). The tag names both the PHP patch and the serversideup GitHub
/// release: a bare `X.Y.Z-frankenphp` tag is an alias of `X.Y-frankenphp`
/// that serversideup's weekly rebuild rewrites, and only the `-vX.Y.Z`
/// suffix, written once by the release event, pins the image. The PHP patch
/// is therefore the one current at that serversideup release, not the newest
/// one. serversideup publishes the FrankenPHP variant for these PHP lines
/// only; no 8.2 image exists, and 8.6 only from the v5 line on.
const FRANKENPHP_IMAGE_TAGS: &[(&str, &str)] = &[
    ("8.3", "8.3.37-frankenphp-v5.2.4"),
    ("8.4", "8.4.28-frankenphp-v5.2.4"),
    ("8.5", "8.5.13-frankenphp-v5.2.4"),
    ("8.6", "8.6.0-frankenphp-v5.2.4"),
];

/// The FrankenPHP image pinned for `php_version` (a minor version such as
/// `8.4`). `None` when no FrankenPHP image exists for that version.
pub fn frankenphp_image(php_version: &str) -> Option<PinnedImage> {
    FRANKENPHP_IMAGE_TAGS
        .iter()
        .find(|(version, _)| *version == php_version)
        .map(|(_, tag)| PinnedImage::new(FRANKENPHP_IMAGE_REPOSITORY, *tag))
}

/// HTTP port FrankenPHP listens on inside the container: the serversideup
/// image default (`CADDY_HTTP_PORT`), unprivileged.
pub const FRANKENPHP_HTTP_PORT: u16 = 8080;

/// Official images of the stateful project members, pinned to a full patch
/// release and bumped by Fadogen releases (ADR 0015). Here the patch tag is
/// the pin, published once, unlike the serversideup tags above.
///
/// One line per major the native side offers, because a project's member
/// carries the image of the major that project uses natively (ADR 0025) and
/// a logical copy at the switch needs the same major on both sides. The
/// majors are those of the service metadata Fadogen downloads; each tag is
/// the current patch of its major and publishes a linux/arm64 variant,
/// checked on the registry when it is written (ADR 0012, the default
/// provider emulates no amd64).
///
/// The patch matters too when the copy goes from native to pod: the dump
/// is read by the member's client, so a member older than the native
/// server can miss what a newer patch writes. PostgreSQL 15.20, 16.16,
/// 17.12 and 18.7 keep a reserved `pg_attver` column option that an
/// older `pg_dump` dumps as is and an older server refuses to load; from
/// those releases on, `pg_dump` strips it and the server drops it.
pub const MARIADB_IMAGE_REPOSITORY: &str = "docker.io/library/mariadb";
const MARIADB_IMAGE_TAGS: &[(&str, &str)] =
    &[("10", "10.11.19"), ("11", "11.8.9"), ("12", "12.3.3")];
pub const MYSQL_IMAGE_REPOSITORY: &str = "docker.io/library/mysql";
const MYSQL_IMAGE_TAGS: &[(&str, &str)] = &[("8", "8.4.13"), ("9", "9.7.4")];
pub const POSTGRESQL_ADMIN_ROLE: &str = "_fadogen_admin";
pub const POSTGRESQL_IMAGE_REPOSITORY: &str = "docker.io/library/postgres";
const POSTGRESQL_IMAGE_TAGS: &[(&str, &str)] = &[
    ("15", "15.20"),
    ("16", "16.16"),
    ("17", "17.12"),
    ("18", "18.7"),
    ("19", "19.0"),
];
pub const REDIS_IMAGE_REPOSITORY: &str = "docker.io/library/redis";
const REDIS_IMAGE_TAGS: &[(&str, &str)] = &[("8", "8.12.1")];
pub const VALKEY_IMAGE_REPOSITORY: &str = "docker.io/valkey/valkey";
const VALKEY_IMAGE_TAGS: &[(&str, &str)] = &[("9", "9.2.1")];

/// Images of the two shared services that become pod members where the
/// platform has no native build of them (ADR 0025), pinned like the rest.
/// One tag each, no table of majors: nothing native sits across from these
/// members, so no rule of same version picks among several. Both tags were
/// checked on their registry when they were written, linux/arm64 variant
/// included. Garage prefixes its release tags with `v`.
pub const TYPESENSE_IMAGE_REPOSITORY: &str = "docker.io/typesense/typesense";
const TYPESENSE_IMAGE_TAG: &str = "30.1";
pub const GARAGE_IMAGE_REPOSITORY: &str = "docker.io/dxflrs/garage";
const GARAGE_IMAGE_TAG: &str = "v2.4.1";

/// The image of a project's Typesense member.
pub fn typesense_image() -> PinnedImage {
    PinnedImage::new(TYPESENSE_IMAGE_REPOSITORY, TYPESENSE_IMAGE_TAG)
}

/// The image of a project's Garage member.
pub fn garage_image() -> PinnedImage {
    PinnedImage::new(GARAGE_IMAGE_REPOSITORY, GARAGE_IMAGE_TAG)
}

/// Constructed in const contexts so an empty catalog fails compilation.
struct ImageSeries {
    repository: &'static str,
    tags: &'static [(&'static str, &'static str)],
    latest: (&'static str, &'static str),
}

impl ImageSeries {
    const fn new(repository: &'static str, tags: &'static [(&'static str, &'static str)]) -> Self {
        assert!(!tags.is_empty(), "each image series needs a pinned version");
        let latest = tags[tags.len() - 1];
        Self {
            repository,
            tags,
            latest,
        }
    }

    fn image(&self, major: &str) -> Option<PinnedImage> {
        self.tags
            .iter()
            .find(|(pinned, _)| *pinned == major)
            .map(|(_, tag)| PinnedImage::new(self.repository, *tag))
    }
}

fn database_images(engine: DatabaseEngine) -> ImageSeries {
    match engine {
        DatabaseEngine::MariaDb => {
            const { ImageSeries::new(MARIADB_IMAGE_REPOSITORY, MARIADB_IMAGE_TAGS) }
        }
        DatabaseEngine::MySql => {
            const { ImageSeries::new(MYSQL_IMAGE_REPOSITORY, MYSQL_IMAGE_TAGS) }
        }
        DatabaseEngine::PostgreSql => {
            const { ImageSeries::new(POSTGRESQL_IMAGE_REPOSITORY, POSTGRESQL_IMAGE_TAGS) }
        }
    }
}

/// The image pinned for `major` of `engine`. `None` when the catalog pins
/// no image for that major: the project that asks for it is refused alone
/// (ADR 0025).
pub fn database_image(engine: DatabaseEngine, major: &str) -> Option<PinnedImage> {
    database_images(engine).image(major)
}

/// The repository and the pinned majors of a cache engine.
fn cache_images(engine: CacheEngine) -> ImageSeries {
    match engine {
        CacheEngine::Redis => const { ImageSeries::new(REDIS_IMAGE_REPOSITORY, REDIS_IMAGE_TAGS) },
        CacheEngine::Valkey => {
            const { ImageSeries::new(VALKEY_IMAGE_REPOSITORY, VALKEY_IMAGE_TAGS) }
        }
    }
}

/// Any pinned image, for the removal paths that build a [`ContainerUnit`]
/// only to read its file name back: a removal never pulls, and no image of
/// a definition Fadogen has stopped honouring may be spelled out by hand.
pub fn removal_placeholder_image() -> PinnedImage {
    PinnedImage::new(MARIADB_IMAGE_REPOSITORY, MARIADB_IMAGE_TAGS[0].1)
}

/// [`database_image`] for a cache engine.
pub fn cache_image(engine: CacheEngine, major: &str) -> Option<PinnedImage> {
    cache_images(engine).image(major)
}

/// The highest major the catalog pins an image for, which a project with no
/// native instance of its engine takes (ADR 0025). The tables are written in
/// ascending major order, asserted by the tag lock test.
pub fn highest_database_major(engine: DatabaseEngine) -> &'static str {
    database_images(engine).latest.0
}

/// Every major the catalog pins an image for, in ascending order, which a
/// bench of the real images walks.
#[cfg(test)]
pub fn database_majors(engine: DatabaseEngine) -> impl Iterator<Item = &'static str> {
    database_images(engine).tags.iter().map(|(major, _)| *major)
}

pub fn highest_cache_major(engine: CacheEngine) -> &'static str {
    cache_images(engine).latest.0
}

/// The server version used when the project has no native instance.
pub fn latest_database_tag(engine: DatabaseEngine) -> &'static str {
    database_images(engine).latest.1
}

/// The major an image tag names: everything before its first dot. Every
/// pinned tag begins with its own major (locked by the tag test), so the
/// resolved image of a member carries the major its volume and its data
/// mount are keyed by.
pub fn image_major(tag: &str) -> &str {
    tag.split('.').next().unwrap_or(tag)
}

/// File name of the reference copy of a project's cache member.
pub fn project_cache_file_name(slug: &str) -> String {
    format!("{}.container", project_cache_container_name(slug))
}

/// Name of a project's cache member container, which is also the unit the
/// Quadlet generator derives from its file.
pub fn project_cache_container_name(slug: &str) -> String {
    format!("{}-cache", project_pod_unit_name(slug))
}

/// File name of the reference copy of a project's database member.
pub fn project_database_file_name(slug: &str) -> String {
    format!("{}.container", project_database_container_name(slug))
}

/// Name of a project's database member container, which is also the unit
/// the Quadlet generator derives from its file.
pub fn project_database_container_name(slug: &str) -> String {
    format!("{}-db", project_pod_unit_name(slug))
}

/// The cache engine AND major a deposited member's rendering records, read
/// off its `Image=` line: the reference copy IS the state, exactly as its
/// `[Install]` section is the desired state (ADR 0017). The major travels
/// with the engine because the member's volume is keyed by both, reading
/// the flavour back but not the major would move a living member's data
/// directory the day a second major is pinned for its engine. `None` when
/// the rendering names no image this catalog pins.
pub fn cache_member_of_deposit(content: &str) -> Option<(CacheEngine, String)> {
    member_image_of_deposit(content).and_then(|(repository, tag)| {
        cache_engine_of_repository(repository).map(|engine| (engine, image_major(tag).to_string()))
    })
}

/// The database engine AND major a deposited member's rendering records,
/// exactly as [`cache_member_of_deposit`] reads the cache's. What the member
/// actually runs is what decides whether the project's data can cross at a
/// switch: the copy only travels between the same version (ADR 0025).
pub fn database_member_of_deposit(content: &str) -> Option<(DatabaseEngine, String)> {
    member_image_of_deposit(content).and_then(|(repository, tag)| {
        database_engine_of_repository(repository)
            .map(|engine| (engine, image_major(tag).to_string()))
    })
}

/// The `Image=` reference a deposited member's rendering names, split into
/// its repository and its tag.
fn member_image_of_deposit(content: &str) -> Option<(&str, &str)> {
    content
        .lines()
        .find_map(|line| line.trim().strip_prefix("Image="))
        .and_then(|reference| reference.trim().rsplit_once(':'))
}

/// The database engine an image repository belongs to, `None` for a
/// repository the catalog does not pin.
fn database_engine_of_repository(repository: &str) -> Option<DatabaseEngine> {
    match repository {
        MARIADB_IMAGE_REPOSITORY => Some(DatabaseEngine::MariaDb),
        MYSQL_IMAGE_REPOSITORY => Some(DatabaseEngine::MySql),
        POSTGRESQL_IMAGE_REPOSITORY => Some(DatabaseEngine::PostgreSql),
        _ => None,
    }
}

/// The cache engine an image repository belongs to, `None` for a repository
/// the catalog does not pin. This is how the cache engine of an already
/// deposited member is read back: the reference copy IS the state, exactly
/// as its `[Install]` section is the desired state (ADR 0017).
pub fn cache_engine_of_repository(repository: &str) -> Option<CacheEngine> {
    match repository {
        REDIS_IMAGE_REPOSITORY => Some(CacheEngine::Redis),
        VALKEY_IMAGE_REPOSITORY => Some(CacheEngine::Valkey),
        _ => None,
    }
}

/// Where the database image mounts its data directory. PostgreSQL moved the
/// volume up from /var/lib/postgresql/data to /var/lib/postgresql in its 18
/// image, whose PGDATA became /var/lib/postgresql/18/docker; the mysqld and
/// mariadbd images keep one path across every major.
fn database_data_mount(engine: DatabaseEngine, major: &str) -> &'static str {
    match engine {
        DatabaseEngine::MariaDb | DatabaseEngine::MySql => "/var/lib/mysql",
        DatabaseEngine::PostgreSql => {
            if major.parse::<u32>().is_ok_and(|major| major >= 18) {
                "/var/lib/postgresql"
            } else {
                "/var/lib/postgresql/data"
            }
        }
    }
}

/// Database engine of a project, from its `.env` `DB_CONNECTION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatabaseEngine {
    MariaDb,
    MySql,
    PostgreSql,
}

impl DatabaseEngine {
    /// How a `.env` spells this engine in `DB_CONNECTION`, which is also
    /// the scheme of a connection URL that has none of its own.
    pub fn connection_name(self) -> &'static str {
        match self {
            Self::MariaDb => "mariadb",
            Self::MySql => "mysql",
            Self::PostgreSql => "pgsql",
        }
    }
}

/// Redis-protocol cache engine of a project. The `.env` only ever says
/// `redis`; the resolution picks Valkey when it is the installed native
/// flavour, Redis otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheEngine {
    Redis,
    Valkey,
}

/// The resolved application identity and its independent volume-scoped
/// administrator. Active reconciliation creates the database and login so
/// the project's `.env` works unchanged in both local modes (ADR 0016).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectDatabase {
    /// Stable bootstrap administrator credential, independent of the app identity.
    pub administrator_password: String,
    pub engine: DatabaseEngine,
    /// The image pinned for the major the project uses natively (ADR 0025),
    /// resolved by [`database_image`]. It carries the major itself, the
    /// tag begins with it, so the volume name and the data mount read it
    /// back through [`image_major`] and a member can never name a major no
    /// image exists for.
    pub image: PinnedImage,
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
}

/// The project's cache as its `.env` describes it, with the engine and the
/// image the resolution settled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectCache {
    pub engine: CacheEngine,
    /// The image pinned for the major the project uses natively, exactly as
    /// [`ProjectDatabase::image`].
    pub image: PinnedImage,
    pub port: u16,
    /// ACL username from `REDIS_URL`; empty means the default user.
    pub username: String,
    /// `REDIS_PASSWORD`; Laravel sends AUTH whenever it is non-empty, so
    /// the server must be started with the same credential.
    pub password: String,
    /// Logical database selected by the `REDIS_URL` path (e.g. `5`),
    /// preserved into the rebuilt pinned URL of the PHP member.
    pub redis_database: Option<String>,
    /// Non-identity query options of `REDIS_URL`, preserved likewise.
    pub options: Vec<(String, String)>,
    /// The key prefixes the project's keys carry, which the copy at a mode
    /// switch works under; the member itself is rendered without them.
    pub prefixes: CachePrefixes,
}

/// The key prefixes a project's cache keys carry, which is the only thing
/// that tells one project's keys from another's inside an instance both
/// modes share (ADR 0025): a switch scans, prunes and migrates under them
/// and touches nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CachePrefixes {
    /// The prefixes the project's own configuration gives its keys, in the
    /// order the derivation reads them. Never empty, and no prefix of them
    /// is: a prefix matching every key would carry every project's.
    Known(Vec<String>),
    /// Nothing says which keys belong to this project, so none of them
    /// crosses: a Symfony project, which names its cache pools and its
    /// Messenger streams itself, or a Laravel project whose connection
    /// prefix is emptied on purpose.
    Unknown,
}

/// A URL a project's `.env` points at the host loopback, split so the pod
/// can re-address it on the host gateway: everything but the host travels
/// over verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedEndpoint {
    pub scheme: String,
    /// Absent when the URL relies on the scheme's default port.
    pub port: Option<u16>,
    /// Everything after the authority, leading slash included; empty when
    /// the URL is an origin, which is what Fadogen writes.
    pub path: String,
}

impl SharedEndpoint {
    /// The same URL with `host` in place of the loopback it was read from.
    pub fn on_host(&self, host: &str) -> String {
        let Self { scheme, port, path } = self;
        let port = port.map(|port| format!(":{port}")).unwrap_or_default();
        format!("{scheme}://{host}{port}{path}")
    }
}

/// The address a pod member joins the shared native Reverb on, resolved
/// from the project's `.env` and the installed service's port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedReverb {
    pub port: u16,
    /// `http` whenever the `.env` went through the Proxy local: the member
    /// joins the server directly, and a pod trusts no local CA.
    pub scheme: String,
}

/// Address every member of a pod reaches another member on: they share one
/// network namespace (ADR 0013).
const POD_LOOPBACK: &str = "127.0.0.1";

/// The Typesense member of a pod, on a platform with no native Typesense.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectTypesense {
    pub image: PinnedImage,
    /// The `.env`'s `TYPESENSE_PORT`: the member listens there inside the
    /// pod, so only the host the PHP member is handed moves.
    pub port: u16,
}

/// The Garage member of a pod, on a platform with no native Garage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectGarage {
    pub image: PinnedImage,
    /// The `.env`'s `AWS_BUCKET`, which the initialization creates; `None`
    /// when the `.env` names none.
    pub bucket: Option<String>,
}

/// S3 port of a Garage member inside its pod, with the RPC and admin ports
/// the configuration derives beside it. A constant and not the `.env`'s
/// port: the member reads its port in a configuration file that lives in a
/// volume, written at a gesture, and a port that followed the `.env` would
/// go stale at every redeposit no gesture drives. The PHP member is pinned
/// to this address instead, a real variable outranking the `.env`.
pub const GARAGE_MEMBER_S3_PORT: u16 = 3900;

/// Every port the Garage member binds inside its pod: S3, then the RPC and
/// admin ports the configuration derives beside it
/// ([`GarageConfig::derived_ports`](crate::domain::services::garage::model::GarageConfig::derived_ports)).
pub const GARAGE_MEMBER_PORTS: [u16; 3] = [
    GARAGE_MEMBER_S3_PORT,
    GARAGE_MEMBER_S3_PORT + 1,
    GARAGE_MEMBER_S3_PORT + 3,
];

/// Peering port of a Typesense member, the server's default, bound beside
/// its API port.
pub const TYPESENSE_MEMBER_PEERING_PORT: u16 = 8107;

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

/// Where the Garage member reads its configuration, in its first volume.
pub const GARAGE_MEMBER_CONFIG_DIR: &str = "/etc/garage";
pub const GARAGE_MEMBER_CONFIG_PATH: &str = "/etc/garage/garage.toml";
pub const GARAGE_MEMBER_META_DIR: &str = "/var/lib/garage/meta";
pub const GARAGE_MEMBER_DATA_DIR: &str = "/var/lib/garage/data";

/// What a project pod owes to the host it runs on, every field a fact of
/// the platform and none of the project. Plain data like the rest of the
/// spec: [`Platform::pod_host`](crate::domain::services::mode::engine::Platform::pod_host)
/// resolves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodHost {
    /// Address the pod reaches the host loopback on
    /// ([`Platform::host_gateway`](crate::domain::services::mode::engine::Platform::host_gateway)),
    /// `None` on a platform with no measured gateway: the shared services
    /// are native and the pod joins them there (ADR 0025).
    pub gateway: Option<&'static str>,
    /// Network of the pod
    /// ([`pod_network`](crate::domain::services::mode::engine::pod_network)):
    /// the shared network Unit, or the pod's own mapping to the host
    /// loopback where Podman takes no bridge beside it.
    pub network: PodNetwork,
    /// User the PHP member runs as
    /// ([`php_member_user`](crate::domain::services::mode::engine::php_member_user)),
    /// `None` for the image default. The PHP member alone carries it: the
    /// database and cache members keep their image's user on every platform.
    pub php_user: Option<ContainerUser>,
    /// SELinux relabel of the project tree's bind mount
    /// ([`project_mount_relabel`](crate::domain::services::mode::engine::project_mount_relabel)),
    /// `None` for a mount left unlabeled. The named volumes of the database
    /// and cache members never carry it.
    pub project_relabel: Option<MountRelabel>,
}

/// One project as the dynamic catalog needs it, all fields plain data so the
/// caller resolves database state (default PHP version, allocated port) first.
pub struct ProjectPodSpec<'a> {
    /// Unique hostname slug of the project, from its local URL. Unit names
    /// derived from it end up on remote shell command lines re-split by
    /// `podman machine ssh`, so it must be lowercase alphanumeric plus
    /// hyphens; the constructors assert it in every build.
    pub slug: &'a str,
    /// Paths as resolved for the container engine, including WSL drive translation.
    pub path: &'a str,
    pub webroot: &'a str,
    /// The image selected when resolving the project.
    pub php_image: PinnedImage,
    /// User PHP settings of that version, read from the native php.ini
    /// (issue #56): the container derives its `PHP_*` variables from them,
    /// so a memory_limit raised in native mode survives the switch.
    pub php_config: PhpConfig,
    /// Host loopback port the pod publishes (ADR 0014, `ensure_container_port`).
    pub container_port: u16,
    /// Whether the project is switched on. Quadlet-generated services cannot
    /// be enabled through systemctl, so the presence of the pod's `[Install]`
    /// section is the desired state itself (ADR 0017).
    pub enabled: bool,
    /// Whether the project opted into Laravel Octane (ADR 0014): the PHP
    /// member then runs `octane:start` on FrankenPHP instead of the image's
    /// classic-mode CMD, always without `--watch` (ADR 0018).
    pub octane: bool,
    /// Short persistent identity of the project (derived from its database
    /// id), part of every data volume name: ADR 0017 retains a deleted
    /// project's volumes, and a later project reusing the slug must never
    /// mount them. Lowercase alphanumeric only; asserted like the slug.
    pub volume_key: &'a str,
    /// What the pod owes to the host it runs on
    /// ([`Platform::pod_host`](crate::domain::services::mode::engine::Platform::pod_host)).
    pub host: PodHost,
    /// Database member of the pod, derived from the project's `.env`
    /// (`DB_CONNECTION`); `None` for SQLite or no database at all.
    pub database: Option<&'a ProjectDatabase>,
    /// Cache member of the pod, derived from the project's `.env`
    /// (`CACHE_STORE`, `QUEUE_CONNECTION`, `SESSION_DRIVER`).
    pub cache: Option<&'a ProjectCache>,
    /// Whether the project's `.env` indexes on the machine's own Typesense:
    /// the PHP member reaches it on the host gateway, on the `.env`'s own
    /// port, unless the pod carries [`Self::typesense_member`].
    pub typesense: bool,
    /// The Typesense member of the pod, where the platform has no native
    /// Typesense for the gateway to lead to (ADR 0025).
    pub typesense_member: Option<&'a ProjectTypesense>,
    /// The S3 endpoint the project's `.env` puts on the host loopback, the
    /// native Garage: re-addressed on the gateway, port and path kept,
    /// unless the pod carries [`Self::garage_member`].
    pub s3_endpoint: Option<&'a SharedEndpoint>,
    /// The Garage member of the pod, where the platform has no native
    /// Garage.
    pub garage_member: Option<&'a ProjectGarage>,
    /// The shared native Reverb the project's `.env` addresses, already
    /// resolved to the address the member joins the server on.
    pub reverb: Option<&'a SharedReverb>,
}

/// Asserts that a project slug is shell-safe: lowercase alphanumeric plus
/// hyphens, never empty. Always on, release builds included: the only slug
/// producer is `caddy::sanitize_hostname`, so a violation is a programming
/// error upstream, and the names reach remote shell command lines.
fn assert_shell_safe_slug(slug: &str) {
    assert!(
        !slug.is_empty()
            && slug
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
        "project slug {slug:?} is not shell-safe ([a-z0-9-] only)"
    );
}

/// Unit name of a project's pod; the member names derive from it so the
/// `Pod=` reference and the pod file can never drift apart.
fn project_pod_unit_name(slug: &str) -> String {
    format!("fadogen-{slug}")
}

/// File name of a project's deposited pod Quadlet, for reading the desired
/// state back from its host reference copy (ADR 0017) without building the
/// full spec.
pub fn project_pod_file_name(slug: &str) -> String {
    format!("{}.pod", project_pod_unit_name(slug))
}

/// The member-container roles the catalog emits between the slug and the
/// `.container` extension (`fadogen-<slug>-<role>.container`), in the order
/// [`project_units`] deposits them, which is the order the project's own
/// panel reads them in.
pub const MEMBER_CONTAINER_ROLES: &[&str] = &["php", "db", "cache", "typesense", "garage"];

/// Whether `file_name` is a Unit file (or applied marker) this catalog and
/// the mode layer could have produced for `slug`. Attribution by shape, not
/// by prefix length: `fadogen-app-php.container` is the living `app` project's
/// PHP member, never a file of a deleted `app-php` project, a `.pod` (and
/// the `.applied` marker) carries the bare slug, a `.container` a known
/// member role, a `.volume` a bare volume key and a known engine (review of
/// PR #63).
/// Every Unit file name this catalog can have emitted for `slug` with
/// `volume_key`: the blind-removal set for a deleted project whose deposit
/// left NO host reference at all, a boundary failure during the first
/// deposit's reload can strand remote Quadlets with zero host files, and
/// once the row is gone only the identity the deletion still knows can
/// make that residue discoverable (review of PR #63).
pub fn project_unit_file_names(slug: &str, volume_key: &str) -> Vec<String> {
    let mut names = vec![format!("fadogen-{slug}.pod")];
    for role in MEMBER_CONTAINER_ROLES {
        names.push(format!("fadogen-{slug}-{role}.container"));
    }
    for engine in member_volume_keys() {
        names.push(format!("fadogen-{slug}-{volume_key}-{engine}-data.volume"));
    }
    names
}

/// The project slug a reference-directory file name claims through one of
/// the catalog's emitted shapes, if any: the inverse of
/// [`file_belongs_to_project`], for the orphan scan that must discover a
/// slug from ANY residue, a partial deposit can leave member copies behind
/// with no `.pod` copy at all, and a scan keyed on `.pod` files alone would
/// never reclaim them (review of PR #63).
pub fn project_slug_of_file(file_name: &str) -> Option<&str> {
    let rest = file_name.strip_prefix("fadogen-")?;
    if let Some(slug) = rest
        .strip_suffix(".pod")
        .or_else(|| rest.strip_suffix(".applied"))
        .or_else(|| rest.strip_suffix(".stop-pending"))
    {
        return (!slug.is_empty()).then_some(slug);
    }
    if let Some(stem) = rest.strip_suffix(".container") {
        return MEMBER_CONTAINER_ROLES.iter().find_map(|role| {
            stem.strip_suffix(role)
                .and_then(|s| s.strip_suffix('-'))
                .filter(|slug| !slug.is_empty())
        });
    }
    if let Some(identity) = rest.strip_suffix("-data.volume") {
        return member_volume_keys().iter().find_map(|engine| {
            identity
                .strip_suffix(engine.as_str())
                .and_then(|s| s.strip_suffix('-'))
                .and_then(|s| s.rsplit_once('-'))
                .filter(|(slug, key)| {
                    !slug.is_empty()
                        && !key.is_empty()
                        && key.chars().all(|c| c.is_ascii_alphanumeric())
                })
                .map(|(slug, _)| slug)
        });
    }
    None
}

pub fn file_belongs_to_project(slug: &str, file_name: &str) -> bool {
    let Some(rest) = file_name
        .strip_prefix("fadogen-")
        .and_then(|rest| rest.strip_prefix(slug))
    else {
        return false;
    };
    match rest {
        ".pod" | ".applied" | ".stop-pending" => true,
        _ => {
            let Some(tail) = rest.strip_prefix('-') else {
                return false;
            };
            if let Some(role) = tail.strip_suffix(".container") {
                return MEMBER_CONTAINER_ROLES.contains(&role);
            }
            if let Some(identity) = tail.strip_suffix("-data.volume") {
                // `<volume_key>-<engine>`: the key is bare alphanumeric
                // (see `volume_key`), the engine one this catalog pins.
                return identity.split_once('-').is_some_and(|(key, engine)| {
                    !key.is_empty()
                        && key.chars().all(|c| c.is_ascii_alphanumeric())
                        && member_volume_keys().iter().any(|pinned| pinned == engine)
                });
            }
            false
        }
    }
}

/// Seconds the service of a project pod, and of each of its members, may
/// take to start. The default is the distribution's, 45 s on Fedora 42 and
/// 90 s on Debian 13: written out, the same file behaves the same on every
/// host.
const PROJECT_START_TIMEOUT_SECONDS: u32 = 90;

/// The pod grouping one project's containers (ADR 0013): its generated
/// service starts and stops the whole project.
///
/// Network-facing directives live here, never on the members: the pod takes
/// the network its host gives it and publishes the project's allocated port
/// to FrankenPHP's HTTP port on the host loopback (ADR 0014). A switched-on
/// project gets an `[Install]` section so systemd brings the pod back at
/// Machine boot; a switched-off one gets none, the section's presence in the
/// deposited file is the desired state, `systemctl --user enable` being
/// refused on Quadlet-generated services (ADR 0017).
pub fn project_pod(spec: &ProjectPodSpec) -> PodUnit {
    assert_shell_safe_slug(spec.slug);
    assert_shell_safe_volume_key(spec.volume_key);
    let name = project_pod_unit_name(spec.slug);
    let mut unit = PodUnit::new(&name);
    unit.description = Some(format!("Fadogen project {}", spec.slug));
    unit.pod_name = Some(name);
    unit.networks = vec![spec.host.network.clone()];
    unit.ports = vec![PublishedPort::loopback_to(
        spec.container_port,
        FRANKENPHP_HTTP_PORT,
    )];
    unit.start_timeout_seconds = Some(PROJECT_START_TIMEOUT_SECONDS);
    unit.install = spec.enabled.then_some(InstallTarget::Default);
    // The project's persistent identity travels in the deposited file: a
    // later project reusing the slug must never inherit its desired state
    // (review of PR #63).
    unit.identity = Some(spec.volume_key.into());
    unit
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
    let mut unit = ContainerUnit::new(&name, spec.php_image.clone());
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
    unit.environment
        .extend(php_ini_environment(&spec.php_config));
    // The .env may point at a Unix socket (DB_HOST=localhost with the mysql
    // driver), a foreign hostname (db, redis) or a URL carrying its own
    // host, while the stateful members only listen on the pod loopback.
    // Real environment variables outrank the .env (phpdotenv's immutable
    // writer, the same mechanism as MAIL_HOST above): the member is pinned
    // to the derived connection wholesale, host normalized to the pod
    // loopback, socket cleared, URL neutralized (an empty url is falsy for
    // Laravel's ConfigurationUrlParser, so the split keys below apply).
    if let Some(database) = spec.database {
        let connection = database.engine.connection_name();
        // The pinned URL is always rebuilt on the derived identity and the
        // pod loopback, residual options (a charset, serverVersion, ...)
        // preserved: Doctrine reads only DATABASE_URL, an empty one would
        // strand a Symfony project, which has no Laravel split keys to fall
        // back to, and for Laravel the URL merges to exactly the pinned
        // split keys.
        let db_url = rebuild_connection_url(
            database.url_scheme.as_deref().unwrap_or(connection),
            &database.username,
            &database.password,
            database.port,
            Some(&database.database),
            &database.options,
        );
        unit.environment.extend([
            // Doctrine (Symfony) and pre-11 Laravel read DATABASE_URL:
            // pinned to the same value as DB_URL.
            EnvVar::new("DB_URL", db_url.clone()),
            EnvVar::new("DATABASE_URL", db_url),
            EnvVar::new("DB_CONNECTION", connection),
            EnvVar::new("DB_HOST", "127.0.0.1"),
            EnvVar::new("DB_PORT", database.port.to_string()),
            EnvVar::new("DB_DATABASE", &database.database),
            EnvVar::new("DB_USERNAME", &database.username),
            EnvVar::new("DB_PASSWORD", &database.password),
            EnvVar::new("DB_SOCKET", ""),
        ]);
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
    unit.volumes = vec![project];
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
        let artisan = super::quadlet::quote_word(&format!("{path}/artisan"));
        unit.exec = Some(format!(
            "php {artisan} octane:start --server=frankenphp --host=0.0.0.0 \
             --port={FRANKENPHP_HTTP_PORT}"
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
fn php_ini_environment(config: &PhpConfig) -> Vec<EnvVar> {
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

/// Rebuilds a normalized connection URL on the loopback: derived identity
/// in the components, residual options in the query (which outranks the
/// components on re-read, consistently with the derivation's own merge).
/// Components are percent-encoded.
///
/// The PHP member is pinned to it, and a native switch plan writes the same
/// shape back into the project's `.env` when its port moves, both address
/// 127.0.0.1, the pod loopback there and the machine's own here.
pub(crate) fn rebuild_connection_url(
    scheme: &str,
    username: &str,
    password: &str,
    port: u16,
    database: Option<&str>,
    options: &[(String, String)],
) -> String {
    use std::fmt::Write;
    let mut url = format!("{scheme}://");
    if !username.is_empty() || !password.is_empty() {
        url.push_str(&percent_encode(username));
        if !password.is_empty() {
            url.push(':');
            url.push_str(&percent_encode(password));
        }
        url.push('@');
    }
    let _ = write!(url, "127.0.0.1:{port}");
    if let Some(database) = database {
        url.push('/');
        url.push_str(&percent_encode(database));
    }
    let mut separator = '?';
    for (key, value) in options {
        url.push(separator);
        separator = '&';
        url.push_str(&percent_encode(key));
        url.push('=');
        url.push_str(&percent_encode(value));
    }
    url
}

/// `rawurlencode`: everything but the unreserved characters becomes `%XX`.
fn percent_encode(component: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(component.len());
    for byte in component.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*byte as char);
            }
            byte => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

/// Every engine key of a database, in the fixed order the stale-member
/// complement relies on.
const DATABASE_ENGINES: &[DatabaseEngine] = &[
    DatabaseEngine::MariaDb,
    DatabaseEngine::MySql,
    DatabaseEngine::PostgreSql,
];
const CACHE_ENGINES: &[CacheEngine] = &[CacheEngine::Redis, CacheEngine::Valkey];

pub(crate) fn database_engine_key(engine: DatabaseEngine) -> &'static str {
    match engine {
        DatabaseEngine::MariaDb => "mariadb",
        DatabaseEngine::MySql => "mysql",
        DatabaseEngine::PostgreSql => "postgresql",
    }
}

fn cache_engine_key(engine: CacheEngine) -> &'static str {
    match engine {
        CacheEngine::Redis => "redis",
        CacheEngine::Valkey => "valkey",
    }
}

/// Volume keys of the Typesense and Garage members. No major in them, unlike
/// the engines above: both servers open the data directory of their previous
/// release in place, and nothing native sits across from these members for a
/// rule of same version to hold (ADR 0025).
const TYPESENSE_VOLUME_KEY: &str = "typesense";
const GARAGE_CONFIG_VOLUME_KEY: &str = "garageconfig";
const GARAGE_META_VOLUME_KEY: &str = "garagemeta";
const GARAGE_DATA_VOLUME_KEY: &str = "garage";
const SHARED_MEMBER_VOLUME_KEYS: &[&str] = &[
    TYPESENSE_VOLUME_KEY,
    GARAGE_CONFIG_VOLUME_KEY,
    GARAGE_META_VOLUME_KEY,
    GARAGE_DATA_VOLUME_KEY,
];

/// Every engine-and-major key a project's volumes may be named after, in
/// the fixed order the stale-member complement relies on. Built once: the
/// name predicates below run per file over a whole reference directory.
fn member_volume_keys() -> &'static [String] {
    static KEYS: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| {
        let databases = DATABASE_ENGINES.iter().flat_map(|engine| {
            database_images(*engine)
                .tags
                .iter()
                .map(move |(major, _)| volume_engine_key(database_engine_key(*engine), major))
        });
        let caches = CACHE_ENGINES.iter().flat_map(|engine| {
            cache_images(*engine)
                .tags
                .iter()
                .map(move |(major, _)| volume_engine_key(cache_engine_key(*engine), major))
        });
        databases
            .chain(caches)
            .chain(SHARED_MEMBER_VOLUME_KEYS.iter().map(ToString::to_string))
            .collect()
    });
    &KEYS
}

/// The engine-and-major segment of a volume name. A server refuses a data
/// directory another major initialized, so the major is part of the key and
/// not only of the image (ADR 0025).
fn volume_engine_key(engine_key: &str, major: &str) -> String {
    format!("{engine_key}{major}")
}

/// Unit name of a project's data volume, keyed by the project's persistent
/// identity and by engine and major.
pub(crate) fn member_volume_name(slug: &str, volume_key: &str, engine_key: &str) -> String {
    assert_shell_safe_slug(slug);
    assert_shell_safe_volume_key(volume_key);
    assert_shell_safe_volume_key(engine_key);
    format!(
        "{}-{volume_key}-{engine_key}-data",
        project_pod_unit_name(slug)
    )
}

/// Asserts the volume key is shell-safe, like the slug: it lands in Unit
/// names that reach remote shell command lines.
fn assert_shell_safe_volume_key(volume_key: &str) {
    assert!(
        !volume_key.is_empty()
            && volume_key
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()),
        "volume key {volume_key:?} is not shell-safe ([a-z0-9] only)"
    );
}

/// A stateful member of the project pod plus its named data volume: shared
/// shape of the database and cache emitters. The data lives in the named
/// volume of the Machine, never a bind mount (ADR 0016), and the explicit
/// VolumeName survives the project's deletion (ADR 0017). The volume is
/// keyed by engine, never by role: an engine change must not mount the
/// previous engine's datadir, whose on-disk format it cannot read. As a pod
/// member the container publishes no port and joins no network (ADR 0013).
fn stateful_member(
    spec: &ProjectPodSpec,
    role: &str,
    role_label: &str,
    engine_key: &str,
    image: &PinnedImage,
    data_mount: &str,
) -> (VolumeUnit, ContainerUnit) {
    let pod_name = project_pod_unit_name(spec.slug);
    let name = format!("{pod_name}-{role}");
    let volume_name = member_volume_name(spec.slug, spec.volume_key, engine_key);

    let mut volume = VolumeUnit::new(&volume_name);
    volume.description = Some(format!("Fadogen project {} {role_label} data", spec.slug));
    volume.volume_name = Some(volume_name.clone());

    let mut unit = ContainerUnit::new(&name, image.clone());
    unit.description = Some(format!("Fadogen project {} {role_label}", spec.slug));
    unit.container_name = Some(name);
    unit.pod = Some(pod_name);
    unit.volumes = vec![VolumeMount::unit(volume_name, data_mount)];
    unit.restart = Some(RestartPolicy::Always);
    unit.start_timeout_seconds = Some(PROJECT_START_TIMEOUT_SECONDS);
    (volume, unit)
}

/// The project's database member and its named data volume, `None` when the
/// project has none (SQLite, or no database in its `.env`).
///
/// The member listens on the `.env`'s `DB_PORT` inside the pod's shared
/// network namespace, mariadbd and mysqld honour `MYSQL_TCP_PORT`, postgres
/// honours `PGPORT`, so the `.env` stays identical between the two modes.
/// The image bootstraps a stable administrator; the active reconciliation
/// creates the application identity. Migrations stay the developer's gesture.
pub fn project_database(spec: &ProjectPodSpec) -> Option<(VolumeUnit, ContainerUnit)> {
    let database = spec.database?;
    let major = image_major(&database.image.tag);
    let (volume, mut unit) = stateful_member(
        spec,
        "db",
        "database",
        &volume_engine_key(database_engine_key(database.engine), major),
        &database.image,
        database_data_mount(database.engine, major),
    );
    unit.environment = database_environment(database);
    // Numeric loopback app accounts remain distinct from root@localhost,
    // even when the application itself uses the name root.
    unit.exec = match database.engine {
        DatabaseEngine::MariaDb => Some("mariadbd --skip-name-resolve".into()),
        DatabaseEngine::MySql => Some("mysqld --skip-name-resolve".into()),
        DatabaseEngine::PostgreSql => None,
    };
    Some((volume, unit))
}

/// The image's bootstrap environment, independent of the application
/// identity that active reconciliation aligns against an existing volume.
fn database_environment(database: &ProjectDatabase) -> Vec<EnvVar> {
    let port = database.port.to_string();
    match database.engine {
        DatabaseEngine::MariaDb | DatabaseEngine::MySql => {
            let prefix = if database.engine == DatabaseEngine::MariaDb {
                "MARIADB"
            } else {
                "MYSQL"
            };
            vec![
                EnvVar::new("MYSQL_TCP_PORT", port),
                EnvVar::new(
                    format!("{prefix}_ROOT_PASSWORD"),
                    &database.administrator_password,
                ),
                EnvVar::new(format!("{prefix}_ROOT_HOST"), "localhost"),
            ]
        }
        DatabaseEngine::PostgreSql => vec![
            EnvVar::new("PGPORT", port),
            EnvVar::new("POSTGRES_DB", "postgres"),
            EnvVar::new("POSTGRES_USER", POSTGRESQL_ADMIN_ROLE),
            EnvVar::new("POSTGRES_PASSWORD", &database.administrator_password),
            EnvVar::new(
                "POSTGRES_INITDB_ARGS",
                "--auth-host=scram-sha-256 --auth-local=trust",
            ),
        ],
    }
}

/// The project's cache member and its named data volume, `None` when the
/// project has none.
///
/// Neither image has a port env: `Exec=` replaces the image CMD to pass
/// `--port`, so the member listens on the `.env`'s `REDIS_PORT` inside the
/// pod. `/data` is the image workdir where the dump lands.
pub fn project_cache(spec: &ProjectPodSpec) -> Option<(VolumeUnit, ContainerUnit)> {
    let cache = spec.cache?;
    let server = match cache.engine {
        CacheEngine::Redis => "redis-server",
        CacheEngine::Valkey => "valkey-server",
    };
    let (volume, mut unit) = stateful_member(
        spec,
        "cache",
        "cache",
        &volume_engine_key(
            cache_engine_key(cache.engine),
            image_major(&cache.image.tag),
        ),
        &cache.image,
        "/data",
    );
    let mut exec = format!("{server} --port {}", cache.port);
    // Credential words are quoted by the renderer's rules: whitespace,
    // quotes and control characters survive systemd's Exec= splitting.
    if !cache.username.is_empty() {
        // Laravel sends `AUTH user pass` for an ACL user, which requirepass
        // alone (the default user) rejects: the server is started with the
        // matching ACL user, full access like the native single-user setup.
        let credential = if cache.password.is_empty() {
            "nopass".to_string()
        } else {
            format!(">{}", cache.password)
        };
        exec.push_str(" --user ");
        exec.push_str(&super::quadlet::quote_word(&cache.username));
        exec.push_str(" on ");
        exec.push_str(&super::quadlet::quote_word(&credential));
        exec.push_str(" ~* &* +@all");
    } else if !cache.password.is_empty() {
        exec.push_str(" --requirepass ");
        exec.push_str(&super::quadlet::quote_word(&cache.password));
    }
    unit.exec = Some(exec);
    Some((volume, unit))
}

/// File name of the reference copy of a project's Typesense member.
pub fn project_typesense_file_name(slug: &str) -> String {
    format!("{}.container", project_typesense_container_name(slug))
}

/// Name of a project's Typesense member container.
pub fn project_typesense_container_name(slug: &str) -> String {
    format!("{}-typesense", project_pod_unit_name(slug))
}

/// File name of the reference copy of a project's Garage member.
pub fn project_garage_file_name(slug: &str) -> String {
    format!("{}.container", project_garage_container_name(slug))
}

/// Name of a project's PHP member container, the one a terminal in the
/// project runs its PHP in.
pub fn project_php_container_name(slug: &str) -> String {
    format!("{}-php", project_pod_unit_name(slug))
}

/// Name of a project's Garage member container.
pub fn project_garage_container_name(slug: &str) -> String {
    format!("{}-garage", project_pod_unit_name(slug))
}

/// Name of the volume a project's Garage member reads its configuration
/// from, which a gesture writes before the pod starts.
pub fn project_garage_config_volume_name(slug: &str, volume_key: &str) -> String {
    member_volume_name(slug, volume_key, GARAGE_CONFIG_VOLUME_KEY)
}

/// The project's Typesense member and its named data volume, `None` on a
/// platform whose native Typesense the pod joins on the gateway.
///
/// The image's entrypoint is the server, so `Exec=` carries its flags alone.
/// The member listens on the `.env`'s `TYPESENSE_PORT` inside the pod, under
/// the key every Fadogen `.env` carries, the native server's own.
pub fn project_typesense(spec: &ProjectPodSpec) -> Option<(VolumeUnit, ContainerUnit)> {
    let typesense = spec.typesense_member?;
    let (volume, mut unit) = stateful_member(
        spec,
        "typesense",
        "Typesense",
        TYPESENSE_VOLUME_KEY,
        &typesense.image,
        "/data",
    );
    unit.exec = Some(format!(
        "--data-dir=/data --api-key={} --api-port={} --enable-cors",
        crate::domain::services::typesense::model::TYPESENSE_API_KEY,
        typesense.port
    ));
    Some((volume, unit))
}

/// The project's Garage member and its three named volumes, configuration
/// first, `None` on a platform whose native Garage the pod joins on the
/// gateway.
///
/// The image holds the `garage` binary and nothing else, no shell and no
/// default configuration: the server reads the file a gesture wrote into
/// the configuration volume.
pub fn project_garage(spec: &ProjectPodSpec) -> Option<(Vec<VolumeUnit>, ContainerUnit)> {
    let garage = spec.garage_member?;
    let (data, mut unit) = stateful_member(
        spec,
        "garage",
        "Garage",
        GARAGE_DATA_VOLUME_KEY,
        &garage.image,
        GARAGE_MEMBER_DATA_DIR,
    );
    let mut volumes = Vec::with_capacity(3);
    let mut mounts = Vec::with_capacity(3);
    for (key, label, target) in [
        (
            GARAGE_CONFIG_VOLUME_KEY,
            "configuration",
            GARAGE_MEMBER_CONFIG_DIR,
        ),
        (GARAGE_META_VOLUME_KEY, "metadata", GARAGE_MEMBER_META_DIR),
    ] {
        let name = member_volume_name(spec.slug, spec.volume_key, key);
        let mut volume = VolumeUnit::new(&name);
        volume.description = Some(format!("Fadogen project {} Garage {label}", spec.slug));
        volume.volume_name = Some(name.clone());
        volumes.push(volume);
        mounts.push(VolumeMount::unit(name, target));
    }
    volumes.push(data);
    mounts.append(&mut unit.volumes);
    unit.volumes = mounts;
    unit.exec = Some(format!("/garage -c {GARAGE_MEMBER_CONFIG_PATH} server"));
    Some((volumes, unit))
}

/// Every member of the pod besides the PHP one, each with the volumes it
/// mounts, in deposit order.
fn project_members(spec: &ProjectPodSpec) -> Vec<(Vec<VolumeUnit>, ContainerUnit)> {
    let single = |pair: Option<(VolumeUnit, ContainerUnit)>| {
        pair.map(|(volume, container)| (vec![volume], container))
    };
    [
        single(project_database(spec)),
        single(project_cache(spec)),
        single(project_typesense(spec)),
        project_garage(spec),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Every member file this project's current spec does NOT emit, among all
/// the files a past `.env` may have deposited: every member container but
/// the PHP one, and one volume per known key. The redeposit removes them so a
/// service dropped from the `.env` (or moved to another engine) can never
/// restart with the pod. Dependency order, volumes first: removal stops in
/// reverse. The named volumes themselves survive in the Machine, only the
/// Unit files go, the purge stays an explicit gesture (ADR 0017).
pub fn project_stale_member_units(spec: &ProjectPodSpec) -> Vec<Unit> {
    assert_shell_safe_slug(spec.slug);
    assert_shell_safe_volume_key(spec.volume_key);
    let emitted: Vec<String> = project_members(spec)
        .into_iter()
        .flat_map(|(volumes, container)| {
            volumes
                .iter()
                .map(Quadlet::file_name)
                .chain([container.file_name()])
                .collect::<Vec<_>>()
        })
        .collect();

    let pod_name = project_pod_unit_name(spec.slug);
    let mut candidates: Vec<Unit> = member_volume_keys()
        .iter()
        .map(|key| VolumeUnit::new(member_volume_name(spec.slug, spec.volume_key, key)).into())
        .collect();
    for role in MEMBER_CONTAINER_ROLES.iter().filter(|role| **role != "php") {
        // Removal only reads names; the image is the constructor's toll.
        candidates.push(
            ContainerUnit::new(format!("{pod_name}-{role}"), removal_placeholder_image()).into(),
        );
    }
    candidates.retain(|unit| !emitted.contains(&unit.file_name()));
    candidates
}

/// The `fadogen` network, shared by every container Fadogen runs. It is
/// strictly isolated: no traffic to any other network, whether that one
/// carries the option or not. Podman 6 isolates a bridge this way when the
/// option is absent, Podman 5.4 only when it is written (ADR 0025).
pub fn fadogen_network() -> NetworkUnit {
    let mut unit = NetworkUnit::new(FADOGEN_NETWORK_UNIT);
    unit.description = Some("Fadogen network".into());
    unit.network_name = Some(FADOGEN_NETWORK_UNIT.into());
    unit.options = vec![("isolate".into(), "strict".into())];
    unit
}

/// One Unit a past release deposited that Fadogen no longer delivers. Only
/// the two names a removal needs are kept, the file to delete and the
/// service to stop first (ADR 0013), frozen exactly as they were written
/// into the Machine: nothing derives them again, and no image, volume or
/// port of a definition Fadogen has stopped honouring survives here.
pub struct RetiredUnit {
    pub file_name: &'static str,
    pub service_name: &'static str,
}

/// The Units the reconciliation removes from a Machine that still holds
/// them. Mailpit left the catalog with ADR 0025: its container published
/// the same 1025 and 8025 as the native binary, which now serves both
/// modes, so a surviving deposit would fight it for the ports.
pub const RETIRED_UNITS: &[RetiredUnit] = &[RetiredUnit {
    file_name: "mailpit.container",
    service_name: "mailpit.service",
}];

/// The network Unit behind `pod_network`, `None` for a pod network written
/// as it is, which has no Unit to deliver.
pub fn pod_network_unit(pod_network: &PodNetwork) -> Option<NetworkUnit> {
    match pod_network {
        PodNetwork::Unit(name) if name == FADOGEN_NETWORK_UNIT => Some(fadogen_network()),
        PodNetwork::Unit(_) | PodNetwork::Verbatim(_) => None,
    }
}

/// Every Unit Fadogen deposits beside the projects, given the network their
/// pods take. Mailpit left the catalog with ADR 0025, the shared services
/// are native and the pods join them on the host gateway, so the network
/// Unit the pods join, which isolates them from the user's other containers,
/// is the whole static catalog, and pods that join none leave it empty.
pub fn fadogen_units(pod_network: &PodNetwork) -> Vec<Unit> {
    pod_network_unit(pod_network)
        .into_iter()
        .map(Unit::from)
        .collect()
}

/// Every Unit of one project: pod first so its members can reference it,
/// then each stateful member, its volumes before its container.
pub fn project_units(spec: &ProjectPodSpec) -> Vec<Unit> {
    let mut units = vec![project_pod(spec).into(), project_php(spec).into()];
    for (volumes, container) in project_members(spec) {
        units.extend(volumes.into_iter().map(Unit::from));
        units.push(container.into());
    }
    units
}

#[cfg(test)]
mod tests;
