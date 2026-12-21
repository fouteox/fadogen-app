//! The Units Fadogen delivers: the static catalog (the `fadogen` network) and
//! the dynamic per-project catalog (one pod, its FrankenPHP container, and
//! the stateful members, database and cache, with their named volumes).
//!
//! Definitions only; depositing and starting them is the orchestration's job.

use super::model::{
    ContainerUnit, ContainerUser, EnvVar, InstallTarget, MountRelabel, NetworkUnit, PathNaming,
    PinnedImage, PodNetwork, PodUnit, PodmanSecret, PublishedPort, RestartPolicy, SecretMount,
    Unit, VolumeMount, VolumeUnit,
};
use super::quadlet::Quadlet;
use crate::domain::projects::ProjectRuntime;
use crate::domain::services::mailpit::MAILPIT_SMTP_PORT;
use crate::domain::services::php::model::PhpConfig;
use std::path::Path;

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

/// Toolchains for the Laravel 0.x skeletons, including linux/arm64.
/// The same pin drives the pre-pull, write probe and rendered Unit.
pub fn application_image(runtime: ProjectRuntime, php_version: &str) -> Option<PinnedImage> {
    match runtime {
        ProjectRuntime::Php => frankenphp_image(php_version),
        ProjectRuntime::LaravelRust => {
            Some(PinnedImage::new("docker.io/library/rust", "1.100.1-trixie"))
        }
        ProjectRuntime::LaravelGo => Some(PinnedImage::new(
            "docker.io/library/golang",
            "1.27.5-trixie",
        )),
        ProjectRuntime::Ambiguous => None,
    }
}

/// Shared application port, also the default of the FrankenPHP image.
pub const APPLICATION_HTTP_PORT: u16 = 8080;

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

/// The repository and the pinned majors of a database engine.
fn database_images(
    engine: DatabaseEngine,
) -> (&'static str, &'static [(&'static str, &'static str)]) {
    match engine {
        DatabaseEngine::MariaDb => (MARIADB_IMAGE_REPOSITORY, MARIADB_IMAGE_TAGS),
        DatabaseEngine::MySql => (MYSQL_IMAGE_REPOSITORY, MYSQL_IMAGE_TAGS),
        DatabaseEngine::PostgreSql => (POSTGRESQL_IMAGE_REPOSITORY, POSTGRESQL_IMAGE_TAGS),
    }
}

fn pinned_image(
    repository: &'static str,
    tags: &[(&str, &str)],
    major: &str,
) -> Option<PinnedImage> {
    tags.iter()
        .find(|(pinned, _)| *pinned == major)
        .map(|(_, tag)| PinnedImage::new(repository, *tag))
}

/// The image pinned for `major` of `engine`. `None` when the catalog pins
/// no image for that major: the project that asks for it is refused alone
/// (ADR 0025).
pub fn database_image(engine: DatabaseEngine, major: &str) -> Option<PinnedImage> {
    let (repository, tags) = database_images(engine);
    pinned_image(repository, tags, major)
}

/// The repository and the pinned majors of a cache engine.
fn cache_images(engine: CacheEngine) -> (&'static str, &'static [(&'static str, &'static str)]) {
    match engine {
        CacheEngine::Redis => (REDIS_IMAGE_REPOSITORY, REDIS_IMAGE_TAGS),
        CacheEngine::Valkey => (VALKEY_IMAGE_REPOSITORY, VALKEY_IMAGE_TAGS),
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
    let (repository, tags) = cache_images(engine);
    pinned_image(repository, tags, major)
}

/// The highest major the catalog pins an image for, which a project with no
/// native instance of its engine takes (ADR 0025). The tables are written in
/// ascending major order, asserted by the tag lock test.
pub fn highest_database_major(engine: DatabaseEngine) -> &'static str {
    highest_major(database_images(engine).1)
}

/// Every major the catalog pins an image for, in ascending order, which a
/// bench of the real images walks.
#[cfg(test)]
pub fn database_majors(engine: DatabaseEngine) -> impl Iterator<Item = &'static str> {
    database_images(engine).1.iter().map(|(major, _)| *major)
}

pub fn highest_cache_major(engine: CacheEngine) -> &'static str {
    highest_major(cache_images(engine).1)
}

fn highest_major(tags: &'static [(&'static str, &'static str)]) -> &'static str {
    tags.last().expect("every engine pins at least one major").0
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
    /// How the project tree is named where the Engine runs
    /// ([`Platform::path_naming`](crate::domain::services::mode::engine::Platform::path_naming)):
    /// the mount of the PHP member and every path the member is handed
    /// carry that name.
    pub path_naming: PathNaming,
}

/// One project as the dynamic catalog needs it, all fields plain data so the
/// caller resolves database state (default PHP version, allocated port) first.
pub struct ProjectPodSpec<'a> {
    pub runtime: ProjectRuntime,
    /// Unique hostname slug of the project, from its local URL. Unit names
    /// derived from it end up on remote shell command lines re-split by
    /// `podman machine ssh`, so it must be lowercase alphanumeric plus
    /// hyphens; the constructors assert it in every build.
    pub slug: &'a str,
    /// Absolute path of the project tree on the host.
    pub path: &'a Path,
    /// Classic-mode document root, already resolved from the host tree.
    pub webroot: &'a Path,
    /// Concrete PHP minor version, the `default` sentinel already resolved.
    pub php_version: &'a str,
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
pub const MEMBER_CONTAINER_ROLES: &[&str] =
    &["php", "rust", "go", "db", "cache", "typesense", "garage"];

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
        APPLICATION_HTTP_PORT,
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
///
/// `None` when no FrankenPHP image exists for the project's PHP version.
pub fn project_php(spec: &ProjectPodSpec) -> Option<ContainerUnit> {
    assert_shell_safe_slug(spec.slug);
    let pod_name = project_pod_unit_name(spec.slug);
    let name = project_php_container_name(spec.slug);
    let mut unit = ContainerUnit::new(&name, frankenphp_image(spec.php_version)?);
    unit.description = Some(format!("Fadogen project {} PHP", spec.slug));
    unit.container_name = Some(name);
    unit.pod = Some(pod_name);
    unit.user = spec.host.php_user;
    // Inside the container the tree lives at its mount target, the name the
    // platform gives it where the Engine runs: every path the member is
    // handed follows that name. The resolution of the pod already refused
    // a tree the platform cannot name.
    let naming = spec.host.path_naming;
    let named = |tree: &Path| {
        naming
            .name(tree)
            .expect("resolution already checked the platform names the project tree")
    };
    let path = named(spec.path);
    let webroot = named(spec.webroot);
    unit.environment = vec![
        // The image is told the app lives outside /var/www/html, as its
        // documentation requires for a different mount point.
        EnvVar::new("APP_BASE_DIR", &path),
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
    application_environment(spec, &mut unit, &path);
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
             --port={APPLICATION_HTTP_PORT}"
        ));
    }
    unit.restart = Some(RestartPolicy::Always);
    unit.start_timeout_seconds = Some(PROJECT_START_TIMEOUT_SECONDS);
    Some(unit)
}

const BUILD_VOLUME_KEY: &str = "build";

/// The build volume belongs to this project identity, even after slug reuse.
pub fn project_build_file_name(slug: &str, volume_key: &str) -> String {
    format!(
        "{}.volume",
        member_volume_name(slug, volume_key, BUILD_VOLUME_KEY)
    )
}

fn compiled_role(runtime: ProjectRuntime) -> Option<&'static str> {
    match runtime {
        ProjectRuntime::LaravelRust => Some("rust"),
        ProjectRuntime::LaravelGo => Some("go"),
        _ => None,
    }
}

pub fn compiled_container_name(slug: &str, runtime: ProjectRuntime) -> Option<String> {
    let role = compiled_role(runtime)?;
    Some(format!("{}-{role}", project_pod_unit_name(slug)))
}

/// Both toolchains run entirely in the pod. Dependencies and compiler
/// outputs live on a project-specific Linux volume, away from host builds.
fn compiled_application(spec: &ProjectPodSpec) -> Option<(VolumeUnit, ContainerUnit)> {
    let role = compiled_role(spec.runtime)?;
    let (label, command, cache) = match spec.runtime {
        ProjectRuntime::LaravelRust => (
            "Laravel Rust",
            "cargo run -- serve",
            [
                EnvVar::new("CARGO_HOME", "/var/cache/fadogen/cargo"),
                EnvVar::new("CARGO_TARGET_DIR", "/var/cache/fadogen/target"),
            ],
        ),
        ProjectRuntime::LaravelGo => (
            "Laravel Go",
            "go run .",
            [
                EnvVar::new("GOPATH", "/var/cache/fadogen/go"),
                EnvVar::new("GOCACHE", "/var/cache/fadogen/build"),
            ],
        ),
        _ => return None,
    };
    let image = application_image(spec.runtime, spec.php_version)?;
    let (volume, mut unit) = stateful_member(
        spec,
        role,
        label,
        BUILD_VOLUME_KEY,
        &image,
        "/var/cache/fadogen",
    );
    let path = spec.host.path_naming.name(spec.path).ok()?;
    unit.user = spec.host.php_user;
    // A bad checkout must not send the compiler into a restart loop.
    unit.restart = None;
    unit.exec = Some(command.into());
    unit.environment.extend(cache);
    unit.environment.extend([
        EnvVar::new("SERVER_HOST", "0.0.0.0"),
        EnvVar::new("SERVER_PORT", APPLICATION_HTTP_PORT.to_string()),
        EnvVar::new("APP_URL", format!("https://{}.dev.localhost", spec.slug)),
    ]);
    application_environment(spec, &mut unit, &path);
    unit.working_dir = Some(path);
    Some((volume, unit))
}

fn application_environment(spec: &ProjectPodSpec, unit: &mut ContainerUnit, path: &str) {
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
    if spec.runtime.is_php() {
        unit.environment
            .extend(php_ini_environment(&spec.php_config));
    }
    // The .env may point at a Unix socket (DB_HOST=localhost with the mysql
    // driver), a foreign hostname (db, redis) or a URL carrying its own
    // host, while the stateful members only listen on the pod loopback.
    // Real environment variables outrank the .env (phpdotenv's immutable
    // writer, the same mechanism as MAIL_HOST above): the member is pinned
    // to the derived connection wholesale, host normalized to the pod
    // loopback, socket cleared, URL neutralized (an empty url is falsy for
    // Laravel's ConfigurationUrlParser, so the split keys below apply).
    if let Some(database) = spec.database {
        let connection = match (spec.runtime, database.engine) {
            (
                ProjectRuntime::LaravelRust | ProjectRuntime::LaravelGo,
                DatabaseEngine::PostgreSql,
            ) => "postgres",
            _ => database.engine.connection_name(),
        };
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
        ]);
        // Laravel Go reads DATABASE_URL for its default connection.
        // DB_CONNECTION selects a named entry in Database.Connections,
        // which the official Go starter leaves empty.
        if spec.runtime != ProjectRuntime::LaravelGo {
            unit.environment
                .push(EnvVar::new("DB_CONNECTION", connection));
        }
        unit.environment.extend([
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
    unit.volumes.push(project);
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
                .1
                .iter()
                .map(move |(major, _)| volume_engine_key(database_engine_key(*engine), major))
        });
        let caches = CACHE_ENGINES.iter().flat_map(|engine| {
            cache_images(*engine)
                .1
                .iter()
                .map(move |(major, _)| volume_engine_key(cache_engine_key(*engine), major))
        });
        databases
            .chain(caches)
            .chain(SHARED_MEMBER_VOLUME_KEYS.iter().map(ToString::to_string))
            .chain([BUILD_VOLUME_KEY.to_string()])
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
/// the files a past runtime or `.env` may have deposited. The redeposit
/// removes outdated containers and volume definitions so a
/// service dropped from the `.env` (or moved to another engine) can never
/// restart with the pod. Dependency order, volumes first: removal stops in
/// reverse. The named volumes themselves survive in the Machine, only the
/// Unit files go, the purge stays an explicit gesture (ADR 0017).
pub fn project_stale_member_units(spec: &ProjectPodSpec) -> Vec<Unit> {
    assert_shell_safe_slug(spec.slug);
    assert_shell_safe_volume_key(spec.volume_key);
    let Some(units) = project_units(spec) else {
        return Vec::new();
    };
    let emitted: Vec<String> = units.iter().map(Quadlet::file_name).collect();

    let pod_name = project_pod_unit_name(spec.slug);
    let mut candidates: Vec<Unit> = member_volume_keys()
        .iter()
        .map(|key| VolumeUnit::new(member_volume_name(spec.slug, spec.volume_key, key)).into())
        .collect();
    for role in MEMBER_CONTAINER_ROLES {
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
///
/// `None` when the application image or mount cannot be resolved.
pub fn project_units(spec: &ProjectPodSpec) -> Option<Vec<Unit>> {
    let mut units = vec![project_pod(spec).into()];
    if spec.runtime.is_php() {
        units.push(project_php(spec)?.into());
    } else {
        let (volume, app) = compiled_application(spec)?;
        units.extend([Unit::from(volume), Unit::from(app)]);
    }
    for (volumes, container) in project_members(spec) {
        units.extend(volumes.into_iter().map(Unit::from));
        units.push(container.into());
    }
    Some(units)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::units::quadlet::Quadlet;
    use std::collections::HashMap;

    #[test]
    fn the_retired_catalog_names_the_mailpit_unit_and_its_service() {
        // What a past release deposited and this one no longer delivers.
        // The names are frozen as they were written into the Machine: the
        // removal reads them, nothing derives them again.
        let retired: Vec<(&str, &str)> = RETIRED_UNITS
            .iter()
            .map(|unit| (unit.file_name, unit.service_name))
            .collect();
        assert_eq!(retired, [("mailpit.container", "mailpit.service")]);
    }

    #[test]
    fn no_retired_unit_is_still_delivered() {
        // A name in both lists would have the reconciliation remove what it
        // just deposited, once per launch.
        let delivered: Vec<String> = fadogen_units(&spec().host.network)
            .iter()
            .map(Quadlet::file_name)
            .collect();
        for retired in RETIRED_UNITS {
            assert!(
                !delivered.contains(&retired.file_name.to_string()),
                "{} is retired and delivered at once",
                retired.file_name
            );
        }
    }

    #[test]
    fn the_static_catalog_delivers_the_network_alone() {
        // Mailpit left the catalog with ADR 0025: it is native only, and
        // the pods reach it on the host gateway. Nothing else is shared
        // between projects, so the network, which isolates the pods from
        // the user's other containers, is all that is left.
        let names: Vec<String> = fadogen_units(&spec().host.network)
            .iter()
            .map(Quadlet::file_name)
            .collect();
        assert_eq!(names, ["fadogen.network"]);
    }

    #[test]
    fn the_static_catalog_is_empty_where_the_pods_join_no_network_unit() {
        // On a rootless Linux host every pod carries its own pasta mapping
        // and Podman refuses a bridge beside it: `fadogen.network` would
        // have no pod to isolate, so it is not delivered (ADR 0025).
        assert!(fadogen_units(&linux_spec().host.network).is_empty());
    }

    #[test]
    fn frankenphp_image_is_pinned_per_php_version() {
        let image = frankenphp_image("8.4").expect("PHP 8.4 has a FrankenPHP image");
        assert_eq!(image.repository, "docker.io/serversideup/php");
        assert_eq!(image.tag, "8.4.28-frankenphp-v5.2.4");
        assert_eq!(frankenphp_image("7.4"), None);
    }

    #[test]
    fn frankenphp_tags_carry_a_php_patch_and_a_serversideup_release() {
        // Both `X.Y-frankenphp` and `X.Y.Z-frankenphp` are rewritten by
        // serversideup's weekly rebuild; only the GitHub release suffix
        // pins the image (ADR 0015).
        let releases: Vec<&str> = FRANKENPHP_IMAGE_TAGS
            .iter()
            .map(|(version, tag)| {
                let rest = tag
                    .strip_prefix(version)
                    .and_then(|rest| rest.strip_prefix('.'))
                    .unwrap_or_else(|| panic!("{tag} does not name PHP {version}"));
                let (patch, release) = rest.split_once("-frankenphp-").unwrap_or_else(|| {
                    panic!("{tag} is not a {version}.<patch>-frankenphp-<release> tag")
                });
                assert!(
                    !patch.is_empty() && patch.chars().all(|c| c.is_ascii_digit()),
                    "{tag} does not name a full PHP patch"
                );
                assert!(
                    release.starts_with('v')
                        && release[1..].starts_with(|c: char| c.is_ascii_digit()),
                    "{tag} does not pin a serversideup release"
                );
                release
            })
            .collect();
        // One serversideup release ships every PHP line at once, so a bump
        // that leaves a line behind is a half-done bump.
        assert!(
            releases.windows(2).all(|pair| pair[0] == pair[1]),
            "the FrankenPHP table mixes serversideup releases"
        );
    }

    #[test]
    fn frankenphp_table_covers_the_bundled_php_version() {
        // `bundled-versions.json` pins the PHP minor bundled with the app; a
        // project on that version must be runnable in container mode.
        let bundled = env!("BUNDLED_PHP_VERSION");
        assert!(
            FRANKENPHP_IMAGE_TAGS
                .iter()
                .any(|(version, _)| *version == bundled),
            "no FrankenPHP image tag for bundled PHP {bundled}"
        );
    }

    /// A project as the emitter tests see it: slug `myapp`, code in a path
    /// with a space (the realistic macOS case), PHP 8.4, port 20001 published,
    /// switched on, no stateful services.
    fn spec() -> ProjectPodSpec<'static> {
        ProjectPodSpec {
            slug: "myapp",
            path: Path::new("/Users/dev/My Projects/myapp"),
            webroot: Path::new("/Users/dev/My Projects/myapp/public"),
            runtime: Default::default(),
            php_version: "8.4",
            php_config: PhpConfig::default(),
            container_port: 20001,
            enabled: true,
            octane: false,
            volume_key: "a1b2c3d4",
            host: PodHost {
                gateway: Some("host.containers.internal"),
                network: PodNetwork::Unit("fadogen".into()),
                php_user: None,
                project_relabel: None,
                path_naming: PathNaming::Identity,
            },
            database: None,
            cache: None,
            typesense: false,
            typesense_member: None,
            s3_endpoint: None,
            garage_member: None,
            reverb: None,
        }
    }

    /// The same project on a rootless Linux host, where the pod carries its
    /// own pasta mapping to the host loopback (ADR 0025), and the PHP member
    /// runs as root of the container and mounts the project tree with the
    /// shared relabel (ADR 0014).
    fn linux_spec() -> ProjectPodSpec<'static> {
        ProjectPodSpec {
            host: PodHost {
                gateway: Some("169.254.1.3"),
                network: PodNetwork::Verbatim("pasta:--map-host-loopback,169.254.1.3".into()),
                php_user: Some(ContainerUser::ROOT),
                project_relabel: Some(MountRelabel::Shared),
                path_naming: PathNaming::Identity,
            },
            ..spec()
        }
    }

    /// The same project in the Windows Machine, created with user-mode
    /// networking: the pod joins the shared network as on macOS, and the
    /// member is handed the address that reaches the host loopback,
    /// `host.containers.internal` leading nowhere there (ADR 0025).
    fn windows_spec() -> ProjectPodSpec<'static> {
        ProjectPodSpec {
            host: PodHost {
                gateway: Some("192.168.127.254"),
                ..spec().host
            },
            ..spec()
        }
    }

    /// The database of the Fadogen-generated Laravel `.env`: MariaDB reached as
    /// root with an empty password, on a non-default port (the native
    /// instance had a port conflict) so the port plumbing shows.
    fn mariadb() -> ProjectDatabase {
        ProjectDatabase {
            administrator_password: "managed-secret".into(),
            engine: DatabaseEngine::MariaDb,
            image: database_image(DatabaseEngine::MariaDb, "11").unwrap(),
            port: 3307,
            database: "myapp".into(),
            username: "root".into(),
            password: String::new(),
            options: Vec::new(),
            url_scheme: None,
        }
    }

    fn redis() -> ProjectCache {
        ProjectCache {
            engine: CacheEngine::Redis,
            image: cache_image(CacheEngine::Redis, "8").unwrap(),
            port: 6379,
            username: String::new(),
            password: String::new(),
            redis_database: None,
            options: Vec::new(),
            prefixes: CachePrefixes::Known(vec!["app-database-".into()]),
        }
    }

    #[test]
    fn laravel_go_uses_the_embedded_connection_instead_of_a_named_postgres_entry() {
        let database = ProjectDatabase {
            engine: DatabaseEngine::PostgreSql,
            image: database_image(DatabaseEngine::PostgreSql, "19").unwrap(),
            port: 5432,
            username: "postgres".into(),
            url_scheme: Some("postgres".into()),
            ..mariadb()
        };
        let spec = ProjectPodSpec {
            runtime: ProjectRuntime::LaravelGo,
            database: Some(&database),
            ..linux_spec()
        };
        let (_, app) = compiled_application(&spec).unwrap();
        let rendered = app.render();
        assert!(
            rendered
                .contains("Environment=DATABASE_URL=postgres://postgres@127.0.0.1:5432/myapp\n")
        );
        assert!(!rendered.contains("Environment=DB_CONNECTION="));
    }

    #[test]
    fn compiled_laravel_keeps_the_workdir_and_cache_in_the_pod() {
        for runtime in [ProjectRuntime::LaravelRust, ProjectRuntime::LaravelGo] {
            let mut spec = spec();
            spec.runtime = runtime;
            spec.host.path_naming = PathNaming::WslDrives;
            spec.path = Path::new(r"D:\My Apps\shop $1 50%");
            let (volume, app) = compiled_application(&spec).unwrap();
            assert_eq!(
                volume.file_name(),
                "fadogen-myapp-a1b2c3d4-build-data.volume"
            );
            assert!(
                app.render()
                    .contains("WorkingDir=/mnt/d/My Apps/shop $$1 50%%\n")
            );
            assert!(
                app.render()
                    .contains("Volume=fadogen-myapp-a1b2c3d4-build-data.volume:/var/cache/fadogen")
            );
            assert_eq!(app.volumes[1].target, "/mnt/d/My Apps/shop $1 50%");
            assert!(app.ports.is_empty());
            assert!(app.networks.is_empty());
            assert!(app.secrets.is_empty());
            assert!(
                app.environment
                    .iter()
                    .any(|env| matches!(env.key.as_str(), "GOCACHE" | "CARGO_TARGET_DIR"))
            );
        }
    }

    #[test]
    fn database_image_is_pinned_per_major() {
        // The member carries the image of the major the project uses
        // natively (ADR 0025), so the catalog pins one image per major the
        // native side offers.
        let image = database_image(DatabaseEngine::PostgreSql, "18")
            .expect("PostgreSQL 18 is a major the native side offers");
        assert_eq!(image.repository, "docker.io/library/postgres");
        assert_eq!(image_major(&image.tag), "18");
        let image = database_image(DatabaseEngine::MariaDb, "10")
            .expect("MariaDB 10 is a major the native side offers");
        assert_eq!(image.repository, "docker.io/library/mariadb");
        assert_eq!(image_major(&image.tag), "10");
        assert_eq!(database_image(DatabaseEngine::PostgreSql, "13"), None);
    }

    #[test]
    fn stateful_image_tags_are_full_patch_pins_of_the_majors_the_native_side_offers() {
        // A `latest` or `X.Y` tag floats to whatever the registry serves the
        // day it is pulled; only a full patch tag pins the image (ADR 0015).
        // Redis, Valkey, MariaDB and MySQL number their patch releases
        // X.Y.Z, PostgreSQL X.Y. The majors are those the service metadata
        // Fadogen downloads offers natively, so a project's member can carry
        // the major that project uses natively (ADR 0025); each tag was
        // checked on its registry when it was written, arm64 variant
        // included (ADR 0012). Ascending order is what makes the last entry
        // the highest major.
        for (repository, tags, dots, majors) in [
            (
                MARIADB_IMAGE_REPOSITORY,
                MARIADB_IMAGE_TAGS,
                2,
                &["10", "11", "12"][..],
            ),
            (MYSQL_IMAGE_REPOSITORY, MYSQL_IMAGE_TAGS, 2, &["8", "9"]),
            (
                POSTGRESQL_IMAGE_REPOSITORY,
                POSTGRESQL_IMAGE_TAGS,
                1,
                &["15", "16", "17", "18", "19"],
            ),
            (REDIS_IMAGE_REPOSITORY, REDIS_IMAGE_TAGS, 2, &["8"]),
            (VALKEY_IMAGE_REPOSITORY, VALKEY_IMAGE_TAGS, 2, &["9"]),
        ] {
            assert!(
                repository.starts_with("docker.io/"),
                "{repository} is not fully qualified"
            );
            let pinned: Vec<&str> = tags.iter().map(|(major, _)| *major).collect();
            assert_eq!(
                pinned, majors,
                "{repository} does not pin the majors the native side offers, in ascending order"
            );
            for (major, tag) in tags {
                let parts: Vec<&str> = tag.split('.').collect();
                assert_eq!(
                    parts.len(),
                    dots + 1,
                    "{repository}:{tag} does not pin a full patch release"
                );
                assert!(
                    parts
                        .iter()
                        .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())),
                    "{repository}:{tag} is not a plain numeric version tag"
                );
                // The member's volume name and data mount read the major
                // back off the resolved image, so a tag must name its own.
                assert_eq!(
                    image_major(tag),
                    *major,
                    "{repository}:{tag} does not name major {major}"
                );
            }
        }
    }

    #[test]
    fn the_deposited_database_member_reads_its_engine_and_major_back() {
        // The reference copy IS the state (ADR 0017), and what the member
        // actually runs is what decides whether a copy can cross at the
        // switch: the rule is the same version on both sides (ADR 0025).
        let mut spec = spec();
        let database = mariadb();
        spec.database = Some(&database);
        let (_, unit) = project_database(&spec).expect("database requested");
        assert_eq!(
            database_member_of_deposit(&unit.render()),
            Some((DatabaseEngine::MariaDb, "11".to_string()))
        );
        // A rendering naming no image this catalog pins says nothing.
        assert_eq!(
            database_member_of_deposit("[Container]\nImage=docker.io/library/cockroach:25\n"),
            None
        );
        assert_eq!(database_member_of_deposit(""), None);
    }

    #[test]
    fn project_database_volume_renders_as_expected() {
        // Data lives in a named volume of the Machine, never a bind mount
        // (ADR 0016), and the explicit VolumeName is what survives the
        // project's deletion (ADR 0017).
        let mut spec = spec();
        let database = mariadb();
        spec.database = Some(&database);
        let (volume, _) = project_database(&spec).expect("database requested");
        assert_eq!(
            volume.file_name(),
            "fadogen-myapp-a1b2c3d4-mariadb11-data.volume"
        );
        let expected = "\
[Unit]
Description=Fadogen project myapp database data

[Volume]
VolumeName=fadogen-myapp-a1b2c3d4-mariadb11-data
";
        assert_eq!(volume.render(), expected);
    }

    #[test]
    fn mariadb_container_renders_as_expected() {
        // The member listens on the .env's DB_PORT inside the pod's shared
        // network namespace (mariadbd honours MYSQL_TCP_PORT), so the
        // project's .env stays identical between the two modes. The socket
        // administrator stays independent of the application's root login.
        // As a pod member it publishes no port and joins no network.
        let mut spec = spec();
        let database = mariadb();
        spec.database = Some(&database);
        let (_, unit) = project_database(&spec).expect("database requested");
        assert_eq!(unit.file_name(), "fadogen-myapp-db.container");
        let expected = format!(
            "\
[Unit]
Description=Fadogen project myapp database

[Container]
Image={image}
ContainerName=fadogen-myapp-db
Pod=fadogen-myapp.pod
Exec=mariadbd --skip-name-resolve
Environment=MYSQL_TCP_PORT=3307
Environment=MARIADB_ROOT_PASSWORD=managed-secret
Environment=MARIADB_ROOT_HOST=localhost
Volume=fadogen-myapp-a1b2c3d4-mariadb11-data.volume:/var/lib/mysql

[Service]
Restart=always
TimeoutStartSec=90
",
            image = database.image.reference()
        );
        assert_eq!(unit.render(), expected);
    }

    #[test]
    fn mysql_root_is_recoverable_after_a_volume_restart() {
        let mut spec = spec();
        let mut database = mariadb();
        database.engine = DatabaseEngine::MySql;
        database.username = "app".into();
        database.password = "app-password".into();
        spec.database = Some(&database);
        let (_, unit) = project_database(&spec).unwrap();
        assert!(
            unit.environment
                .iter()
                .any(|env| env.key == "MYSQL_ROOT_PASSWORD")
        );
        assert!(!unit.render().contains("RANDOM_ROOT_PASSWORD"));
    }

    #[test]
    fn mysql_container_renders_as_expected() {
        // Application credentials never replace the managed socket root:
        // image bootstrap is independent of later application rotations.
        let mut spec = spec();
        let database = ProjectDatabase {
            administrator_password: "managed-secret".into(),
            engine: DatabaseEngine::MySql,
            image: database_image(DatabaseEngine::MySql, "8").unwrap(),
            port: 3306,
            database: "myapp".into(),
            username: "app".into(),
            password: "s3cret".into(),
            options: Vec::new(),
            url_scheme: None,
        };
        spec.database = Some(&database);
        let (_, unit) = project_database(&spec).expect("database requested");
        let expected = format!(
            "\
[Unit]
Description=Fadogen project myapp database

[Container]
Image={image}
ContainerName=fadogen-myapp-db
Pod=fadogen-myapp.pod
Exec=mysqld --skip-name-resolve
Environment=MYSQL_TCP_PORT=3306
Environment=MYSQL_ROOT_PASSWORD=managed-secret
Environment=MYSQL_ROOT_HOST=localhost
Volume=fadogen-myapp-a1b2c3d4-mysql8-data.volume:/var/lib/mysql

[Service]
Restart=always
TimeoutStartSec=90
",
            image = database.image.reference()
        );
        assert_eq!(unit.render(), expected);
    }

    #[test]
    fn postgresql_container_renders_as_expected() {
        // Postgres reads PGPORT (the official entrypoint itself relies on
        // it). The stable superuser bootstraps with host SCRAM and local
        // trust; the 17-line image keeps its data under
        // /var/lib/postgresql/data.
        let mut spec = spec();
        let database = ProjectDatabase {
            administrator_password: "managed-secret".into(),
            engine: DatabaseEngine::PostgreSql,
            image: database_image(DatabaseEngine::PostgreSql, "17").unwrap(),
            port: 5432,
            database: "myapp".into(),
            username: "root".into(),
            password: String::new(),
            options: Vec::new(),
            url_scheme: None,
        };
        spec.database = Some(&database);
        let (_, unit) = project_database(&spec).expect("database requested");
        let expected = format!(
            "\
[Unit]
Description=Fadogen project myapp database

[Container]
Image={image}
ContainerName=fadogen-myapp-db
Pod=fadogen-myapp.pod
Environment=PGPORT=5432
Environment=POSTGRES_DB=postgres
Environment=POSTGRES_USER=_fadogen_admin
Environment=POSTGRES_PASSWORD=managed-secret
Environment=\"POSTGRES_INITDB_ARGS=--auth-host=scram-sha-256 --auth-local=trust\"
Volume=fadogen-myapp-a1b2c3d4-postgresql17-data.volume:/var/lib/postgresql/data

[Service]
Restart=always
TimeoutStartSec=90
",
            image = database.image.reference()
        );
        assert_eq!(unit.render(), expected);
    }

    #[test]
    fn passwordless_app_root_keeps_a_managed_socket_administrator() {
        let mut spec = spec();
        let mut database = mariadb();
        database.engine = DatabaseEngine::MySql;
        spec.database = Some(&database);
        let (_, unit) = project_database(&spec).expect("database requested");
        let rendered = unit.render();
        assert!(rendered.contains("Environment=MYSQL_ROOT_PASSWORD=managed-secret\n"));
        assert!(!rendered.contains("MYSQL_ALLOW_EMPTY_ROOT_PASSWORD"));
    }

    #[test]
    fn app_root_password_does_not_replace_the_administrator() {
        let mut spec = spec();
        let mut database = mariadb();
        database.password = "hunter2".into();
        spec.database = Some(&database);
        let (_, unit) = project_database(&spec).expect("database requested");
        let rendered = unit.render();
        assert!(rendered.contains("Environment=MARIADB_ROOT_PASSWORD=managed-secret\n"));
        assert!(!rendered.contains("ALLOW_EMPTY_ROOT_PASSWORD"));

        let mut postgres = mariadb();
        postgres.engine = DatabaseEngine::PostgreSql;
        postgres.password = "hunter2".into();
        spec.database = Some(&postgres);
        let (_, unit) = project_database(&spec).expect("database requested");
        let rendered = unit.render();
        assert!(rendered.contains("Environment=POSTGRES_PASSWORD=managed-secret\n"));
        assert!(!rendered.contains("POSTGRES_HOST_AUTH_METHOD"));
    }

    #[test]
    fn app_user_is_created_by_reconciliation_instead_of_image_bootstrap() {
        let mut spec = spec();
        let mut database = mariadb();
        database.username = "app".into();
        spec.database = Some(&database);
        let (_, unit) = project_database(&spec).expect("database requested");
        let rendered = unit.render();
        assert!(!rendered.contains("RANDOM_ROOT_PASSWORD"));
        assert!(!rendered.contains("MARIADB_USER"));
        assert!(rendered.contains("Environment=MARIADB_ROOT_PASSWORD=managed-secret\n"));
    }

    #[test]
    fn a_percent_in_the_password_travels_as_a_specifier_escape() {
        // systemd expands %-specifiers in unit file values: the renderer
        // must double a literal percent coming from the .env.
        let mut spec = spec();
        let mut database = mariadb();
        database.administrator_password = "50%off".into();
        spec.database = Some(&database);
        let (_, unit) = project_database(&spec).expect("database requested");
        assert!(
            unit.render()
                .contains("Environment=MARIADB_ROOT_PASSWORD=50%%off\n")
        );
    }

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
        let unit = project_php(&spec).expect("PHP 8.4 has a FrankenPHP image");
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
            let unit = project_php(&spec).expect("PHP 8.4 has a FrankenPHP image");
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
            php_version: "8.6",
            ..spec()
        };
        let unit = project_php(&spec).expect("PHP 8.6 has a FrankenPHP image");
        assert_eq!(unit.image.tag, "8.6.0-frankenphp-v5.2.4");
    }

    #[test]
    fn classic_php_member_keeps_the_image_cmd() {
        // Without Octane the serversideup image runs its own FrankenPHP in
        // classic mode (ADR 0014): no Exec= override at all.
        let unit = project_php(&spec()).expect("PHP 8.4 has a FrankenPHP image");
        assert!(!unit.render().contains("Exec="));
    }

    #[test]
    fn php_member_pins_the_derived_connection_over_the_env() {
        // The .env may point at a Unix socket (DB_HOST=localhost with the
        // mysql driver), a foreign hostname (db, redis) or a URL carrying
        // its own host, while the members only listen on the pod loopback.
        // Real environment variables outrank the .env (phpdotenv's
        // immutable writer, the MAIL_HOST mechanism): the PHP member pins
        // the derived connection wholesale, hosts normalized to 127.0.0.1
        // and the URL/socket forms neutralized (an empty DB_URL is falsy
        // for the ConfigurationUrlParser).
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
        let unit = project_php(&spec).expect("PHP 8.4 has a FrankenPHP image");
        let rendered = unit.render();
        for line in [
            "Environment=DB_URL=mariadb://root@127.0.0.1:3307/myapp\n",
            "Environment=DATABASE_URL=mariadb://root@127.0.0.1:3307/myapp\n",
            "Environment=DB_CONNECTION=mariadb\n",
            "Environment=DB_HOST=127.0.0.1\n",
            "Environment=DB_PORT=3307\n",
            "Environment=DB_DATABASE=myapp\n",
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
        let bare = project_php(&self::spec()).expect("PHP 8.4 has a FrankenPHP image");
        let rendered = bare.render();
        assert!(!rendered.contains("DB_HOST"));
        assert!(!rendered.contains("REDIS_HOST"));
    }

    #[test]
    fn php_member_rebuilds_urls_carrying_residual_options() {
        // The pinned URLs are rebuilt on the pod loopback and the derived
        // identity, residual options and Redis' logical database preserved
        // (the query still outranks the components on re-read, consistently
        // with the derivation).
        let mut spec = spec();
        let mut database = mariadb();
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
        let unit = project_php(&spec).expect("PHP 8.4 has a FrankenPHP image");
        let rendered = unit.render();
        assert!(
            rendered.contains(
                "Environment=DB_URL=mariadb://root@127.0.0.1:3307/myapp?charset=latin1\n"
            ),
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
        doctrine.url_scheme = Some("mysql".to_string());
        doctrine.options = vec![("serverVersion".to_string(), "mariadb-11.8.2".to_string())];
        spec.database = Some(&doctrine);
        let unit = project_php(&spec).expect("PHP 8.4 has a FrankenPHP image");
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

    #[test]
    fn stateful_members_reference_exactly_the_pod_unit_they_belong_to() {
        let mut spec = spec();
        let database = mariadb();
        let cache = redis();
        spec.database = Some(&database);
        spec.cache = Some(&cache);
        let pod = project_pod(&spec);
        let (_, db) = project_database(&spec).expect("database requested");
        let (_, cache) = project_cache(&spec).expect("cache requested");
        assert_eq!(db.pod.as_deref(), Some(pod.name.as_str()));
        assert_eq!(cache.pod.as_deref(), Some(pod.name.as_str()));
    }

    #[test]
    #[should_panic(expected = "shell-safe")]
    fn hostile_project_slug_is_rejected_by_the_stateful_constructors() {
        let mut spec = spec();
        let database = mariadb();
        spec.database = Some(&database);
        spec.slug = "my app; rm -rf /";
        project_database(&spec);
    }

    #[test]
    fn a_slug_reuse_never_reaches_the_previous_project_volumes() {
        // ADR 0017 retains a deleted project's volumes; the hostname
        // deduplication only sees live rows, so a later project can reuse
        // the slug. The persistent identity in the volume name keeps the
        // retained data orphaned instead of silently mounted by the new
        // project.
        let mut spec = spec();
        let database = mariadb();
        spec.database = Some(&database);
        let (volume, _) = project_database(&spec).expect("database requested");

        let mut successor = self::spec();
        successor.database = Some(&database);
        successor.volume_key = "9f8e7d6c";
        let (successor_volume, _) = project_database(&successor).expect("database requested");

        assert_ne!(volume.file_name(), successor_volume.file_name());
    }

    #[test]
    #[should_panic(expected = "shell-safe")]
    fn hostile_volume_key_is_rejected_by_the_stateful_constructors() {
        // The key lands in Unit names that reach remote shell command
        // lines, exactly like the slug.
        let mut spec = spec();
        let database = mariadb();
        spec.database = Some(&database);
        spec.volume_key = "id; rm -rf /";
        project_database(&spec);
    }

    #[test]
    fn an_engine_change_gets_a_fresh_volume() {
        // Volumes are engine-keyed: a DB_CONNECTION change between
        // incompatible engines must never mount the previous engine's
        // datadir (the image init would refuse it, or worse). The previous
        // engine's volume survives untouched under its own name, the purge
        // stays an explicit gesture (ADR 0017).
        let mut spec = spec();
        let database = mariadb();
        spec.database = Some(&database);
        let (mariadb_volume, _) = project_database(&spec).expect("database requested");

        let mut postgres = mariadb();
        postgres.engine = DatabaseEngine::PostgreSql;
        spec.database = Some(&postgres);
        let (postgres_volume, _) = project_database(&spec).expect("database requested");

        assert_ne!(mariadb_volume.file_name(), postgres_volume.file_name());
    }

    #[test]
    fn stale_member_units_are_the_complement_of_the_emitted_members() {
        // A .env can stop asking for a service (MySQL to SQLite, Redis
        // dropped) or change engines, and a project with no deposit yet
        // takes the major its native instance runs: the redeposit must know
        // every file a member may have been deposited under before, minus
        // what the current spec emits, so nothing stale can restart with
        // the pod. One candidate per engine
        // AND major, since the volume is keyed by both (ADR 0025).
        // Dependency order (volumes first): removal stops in reverse.
        let mut spec = spec();
        let database = mariadb();
        spec.database = Some(&database);

        let stale: Vec<String> = project_stale_member_units(&spec)
            .iter()
            .map(Quadlet::file_name)
            .collect();
        assert_eq!(
            stale,
            [
                // Every major but the 11 the spec emits.
                "fadogen-myapp-a1b2c3d4-mariadb10-data.volume",
                "fadogen-myapp-a1b2c3d4-mariadb12-data.volume",
                "fadogen-myapp-a1b2c3d4-mysql8-data.volume",
                "fadogen-myapp-a1b2c3d4-mysql9-data.volume",
                "fadogen-myapp-a1b2c3d4-postgresql15-data.volume",
                "fadogen-myapp-a1b2c3d4-postgresql16-data.volume",
                "fadogen-myapp-a1b2c3d4-postgresql17-data.volume",
                "fadogen-myapp-a1b2c3d4-postgresql18-data.volume",
                "fadogen-myapp-a1b2c3d4-postgresql19-data.volume",
                "fadogen-myapp-a1b2c3d4-redis8-data.volume",
                "fadogen-myapp-a1b2c3d4-valkey9-data.volume",
                // The volumes of the two shared members, which a pod only
                // carries where the platform has no native build of them.
                "fadogen-myapp-a1b2c3d4-typesense-data.volume",
                "fadogen-myapp-a1b2c3d4-garageconfig-data.volume",
                "fadogen-myapp-a1b2c3d4-garagemeta-data.volume",
                "fadogen-myapp-a1b2c3d4-garage-data.volume",
                "fadogen-myapp-a1b2c3d4-build-data.volume",
                "fadogen-myapp-rust.container",
                "fadogen-myapp-go.container",
                "fadogen-myapp-cache.container",
                "fadogen-myapp-typesense.container",
                "fadogen-myapp-garage.container",
            ]
        );

        // No stateful service at all: every member file is a candidate.
        spec.database = None;
        let stale: Vec<String> = project_stale_member_units(&spec)
            .iter()
            .map(Quadlet::file_name)
            .collect();
        assert_eq!(
            stale,
            [
                "fadogen-myapp-a1b2c3d4-mariadb10-data.volume",
                "fadogen-myapp-a1b2c3d4-mariadb11-data.volume",
                "fadogen-myapp-a1b2c3d4-mariadb12-data.volume",
                "fadogen-myapp-a1b2c3d4-mysql8-data.volume",
                "fadogen-myapp-a1b2c3d4-mysql9-data.volume",
                "fadogen-myapp-a1b2c3d4-postgresql15-data.volume",
                "fadogen-myapp-a1b2c3d4-postgresql16-data.volume",
                "fadogen-myapp-a1b2c3d4-postgresql17-data.volume",
                "fadogen-myapp-a1b2c3d4-postgresql18-data.volume",
                "fadogen-myapp-a1b2c3d4-postgresql19-data.volume",
                "fadogen-myapp-a1b2c3d4-redis8-data.volume",
                "fadogen-myapp-a1b2c3d4-valkey9-data.volume",
                "fadogen-myapp-a1b2c3d4-typesense-data.volume",
                "fadogen-myapp-a1b2c3d4-garageconfig-data.volume",
                "fadogen-myapp-a1b2c3d4-garagemeta-data.volume",
                "fadogen-myapp-a1b2c3d4-garage-data.volume",
                "fadogen-myapp-a1b2c3d4-build-data.volume",
                "fadogen-myapp-rust.container",
                "fadogen-myapp-go.container",
                "fadogen-myapp-db.container",
                "fadogen-myapp-cache.container",
                "fadogen-myapp-typesense.container",
                "fadogen-myapp-garage.container",
            ]
        );
    }

    #[test]
    fn full_project_units_list_resources_before_their_consumers() {
        // Pod first so members can reference it, then each stateful pair
        // volume before container; the emitter stays total on db/cache (the
        // resolution refused an unpinned major before the spec existed, so
        // only PHP can be missing here).
        let mut spec = spec();
        let database = mariadb();
        let cache = redis();
        spec.database = Some(&database);
        spec.cache = Some(&cache);
        let units = project_units(&spec).expect("PHP 8.4 has a FrankenPHP image");
        let names: Vec<String> = units.iter().map(Quadlet::file_name).collect();
        assert_eq!(
            names,
            [
                "fadogen-myapp.pod",
                "fadogen-myapp-php.container",
                "fadogen-myapp-a1b2c3d4-mariadb11-data.volume",
                "fadogen-myapp-db.container",
                "fadogen-myapp-a1b2c3d4-redis8-data.volume",
                "fadogen-myapp-cache.container",
            ]
        );
    }

    #[test]
    fn switched_off_project_pod_renders_without_install_section() {
        // Quadlet-generated services cannot be enabled through systemctl
        // ("transient or generated"): the presence of [Install] in the
        // deposited file IS the desired state, re-applied by the generator at
        // every daemon-reload. A pod emitted with [Install] unconditionally
        // would switch every project back on at each redeposit, including
        // watcher-detected projects born off (ADR 0017).
        let mut spec = spec();
        spec.enabled = false;
        // Full-file assertion: switching off must strip [Install] and
        // nothing else, the pod keeps its identity line, its network, its
        // published port and its start bound.
        assert_eq!(
            project_pod(&spec).render(),
            "# FadogenProject=a1b2c3d4\n[Unit]\nDescription=Fadogen project myapp\n\n[Pod]\nPodName=fadogen-myapp\nNetwork=fadogen.network\nPublishPort=127.0.0.1:20001:8080\n\n[Service]\nTimeoutStartSec=90\n"
        );
    }

    #[test]
    #[should_panic(expected = "shell-safe")]
    fn hostile_project_slug_is_rejected_by_the_pod_constructor() {
        // Unit names end up on remote shell command lines (`systemctl`,
        // `rm -f`) re-split by `podman machine ssh`: only `[a-z0-9-]` slugs
        // may reach the emitter, in every build.
        let mut spec = spec();
        spec.slug = "my app; rm -rf /";
        project_pod(&spec);
    }

    #[test]
    #[should_panic(expected = "shell-safe")]
    fn hostile_project_slug_is_rejected_by_the_member_constructor() {
        let mut spec = spec();
        spec.slug = "my app; rm -rf /";
        project_php(&spec);
    }

    #[test]
    fn member_references_exactly_the_pod_unit_it_belongs_to() {
        // The Pod= reference and the pod file derive from the same helper;
        // this pins that they can never drift apart.
        let spec = spec();
        let pod = project_pod(&spec);
        let member = project_php(&spec).expect("PHP 8.4 has a FrankenPHP image");
        assert_eq!(member.pod.as_deref(), Some(pod.name.as_str()));
    }

    #[test]
    fn project_php_renders_the_resolved_webroot_with_literal_quotes() {
        for path in ["/Users/dev/myapp", "/Users/dev/My Projects/myapp"] {
            // Joined as text: a host path never reaches the Engine with a
            // backslash, which `Path::join` would put here on Windows.
            let public = format!("{path}/public");
            for webroot in [Path::new(path), Path::new(&public)] {
                let spec = ProjectPodSpec {
                    path: Path::new(path),
                    webroot,
                    ..spec()
                };
                let rendered = project_php(&spec).unwrap().render();
                assert!(rendered.contains(&format!(
                    "Environment=\"CADDY_SERVER_ROOT=\\\"{}\\\"\"\n",
                    webroot.display()
                )));
            }
        }
    }

    #[test]
    fn php_member_routes_mail_to_the_native_mailpit_through_the_host_gateway() {
        // Mailpit is native only (ADR 0025): the member reaches it on the
        // host loopback through the gateway, Laravel by MAIL_HOST and
        // Symfony by MAILER_DSN.
        for octane in [false, true] {
            let spec = ProjectPodSpec { octane, ..spec() };
            let unit = project_php(&spec).unwrap();
            assert!(
                unit.environment
                    .iter()
                    .any(|env| env.key == "MAIL_HOST" && env.value == "host.containers.internal")
            );
            assert!(unit.environment.iter().any(|env| {
                env.key == "MAILER_DSN" && env.value == "smtp://host.containers.internal:1025"
            }));
        }
    }

    #[test]
    fn php_member_reaches_the_native_typesense_through_the_host_gateway() {
        // Typesense stays native in either mode (ADR 0025), so only its
        // host moves: the .env's TYPESENSE_PORT already names the port the
        // native service listens on.
        let indexing = ProjectPodSpec {
            typesense: true,
            ..spec()
        };
        let unit = project_php(&indexing).unwrap();
        assert!(
            unit.environment
                .iter()
                .any(|env| env.key == "TYPESENSE_HOST" && env.value == "host.containers.internal")
        );
        assert!(
            !unit
                .environment
                .iter()
                .any(|env| env.key == "TYPESENSE_PORT")
        );
        // A project that indexes elsewhere keeps its own host.
        let unit = project_php(&spec()).unwrap();
        assert!(
            !unit
                .environment
                .iter()
                .any(|env| env.key == "TYPESENSE_HOST")
        );
    }

    #[test]
    fn php_member_reaches_the_native_garage_through_the_host_gateway() {
        // The `.env` points AWS_ENDPOINT at the host loopback, which from
        // inside the pod is the pod itself: the endpoint is rebuilt on the
        // gateway, its port and path untouched.
        let endpoint = SharedEndpoint {
            scheme: "http".into(),
            port: Some(3900),
            path: String::new(),
        };
        let storing = ProjectPodSpec {
            s3_endpoint: Some(&endpoint),
            ..spec()
        };
        let unit = project_php(&storing).unwrap();
        assert!(unit.environment.iter().any(|env| {
            env.key == "AWS_ENDPOINT" && env.value == "http://host.containers.internal:3900"
        }));
        assert!(
            !project_php(&spec())
                .unwrap()
                .environment
                .iter()
                .any(|env| env.key == "AWS_ENDPOINT")
        );
    }

    fn typesense_member() -> ProjectTypesense {
        ProjectTypesense {
            image: typesense_image(),
            port: 8108,
        }
    }

    fn garage_member() -> ProjectGarage {
        ProjectGarage {
            image: garage_image(),
            bucket: Some("myapp".into()),
        }
    }

    #[test]
    fn the_shared_member_images_are_pinned_to_a_release() {
        // One tag each, checked on Docker Hub when it was written, arm64
        // variant included, which no test here can hold (ADR 0012). Garage
        // prefixes its releases with `v`.
        for (image, repository) in [
            (typesense_image(), "docker.io/typesense/typesense"),
            (garage_image(), "docker.io/dxflrs/garage"),
        ] {
            assert_eq!(image.repository, repository);
            let tag = image.tag.as_str();
            let version = tag.strip_prefix('v').unwrap_or(tag);
            assert!(
                version.contains('.')
                    && version
                        .split('.')
                        .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit())),
                "{repository}:{tag} is not a plain numeric release tag"
            );
        }
    }

    #[test]
    fn the_ports_a_garage_member_binds_are_those_its_configuration_derives() {
        let (rpc, admin) = crate::domain::services::garage::model::GarageConfig::derived_ports(
            GARAGE_MEMBER_S3_PORT,
        )
        .unwrap();
        assert_eq!(GARAGE_MEMBER_PORTS, [GARAGE_MEMBER_S3_PORT, rpc, admin]);
    }

    #[test]
    fn a_typesense_member_listens_on_the_env_port_over_its_own_volume() {
        let typesense = typesense_member();
        let spec = ProjectPodSpec {
            typesense: true,
            typesense_member: Some(&typesense),
            ..windows_spec()
        };
        let (volume, unit) = project_typesense(&spec).expect("a member");
        assert_eq!(
            volume.file_name(),
            "fadogen-myapp-a1b2c3d4-typesense-data.volume"
        );
        assert_eq!(
            unit.render(),
            format!(
                "[Unit]\n\
             Description=Fadogen project myapp Typesense\n\
             \n\
             [Container]\n\
             Image={}\n\
             ContainerName=fadogen-myapp-typesense\n\
             Pod=fadogen-myapp.pod\n\
             Exec=--data-dir=/data --api-key=fadogen-typesense-key --api-port=8108 --enable-cors\n\
             Volume=fadogen-myapp-a1b2c3d4-typesense-data.volume:/data\n\
             \n\
             [Service]\n\
             Restart=always\n\
             TimeoutStartSec=90\n",
                typesense.image.reference()
            )
        );
        // No member without the fact that asks for one.
        assert!(project_typesense(&windows_spec()).is_none());
    }

    #[test]
    fn a_garage_member_mounts_its_configuration_its_metadata_and_its_data() {
        let garage = garage_member();
        let spec = ProjectPodSpec {
            garage_member: Some(&garage),
            ..windows_spec()
        };
        let (volumes, unit) = project_garage(&spec).expect("a member");
        let names: Vec<String> = volumes.iter().map(Quadlet::file_name).collect();
        assert_eq!(
            names,
            [
                "fadogen-myapp-a1b2c3d4-garageconfig-data.volume",
                "fadogen-myapp-a1b2c3d4-garagemeta-data.volume",
                "fadogen-myapp-a1b2c3d4-garage-data.volume",
            ]
        );
        assert_eq!(
            unit.render(),
            format!(
                "[Unit]\n\
             Description=Fadogen project myapp Garage\n\
             \n\
             [Container]\n\
             Image={}\n\
             ContainerName=fadogen-myapp-garage\n\
             Pod=fadogen-myapp.pod\n\
             Exec=/garage -c /etc/garage/garage.toml server\n\
             Volume=fadogen-myapp-a1b2c3d4-garageconfig-data.volume:/etc/garage\n\
             Volume=fadogen-myapp-a1b2c3d4-garagemeta-data.volume:/var/lib/garage/meta\n\
             Volume=fadogen-myapp-a1b2c3d4-garage-data.volume:/var/lib/garage/data\n\
             \n\
             [Service]\n\
             Restart=always\n\
             TimeoutStartSec=90\n",
                garage.image.reference()
            )
        );
        assert_eq!(
            project_garage_config_volume_name("myapp", "a1b2c3d4"),
            "fadogen-myapp-a1b2c3d4-garageconfig-data"
        );
    }

    #[test]
    fn the_shared_members_are_deposited_after_the_database_and_the_cache() {
        let (database, cache, typesense, garage) =
            (mariadb(), redis(), typesense_member(), garage_member());
        let spec = ProjectPodSpec {
            database: Some(&database),
            cache: Some(&cache),
            typesense: true,
            typesense_member: Some(&typesense),
            garage_member: Some(&garage),
            ..windows_spec()
        };
        let names: Vec<String> = project_units(&spec)
            .unwrap()
            .iter()
            .map(Quadlet::file_name)
            .collect();
        assert_eq!(
            names,
            [
                "fadogen-myapp.pod",
                "fadogen-myapp-php.container",
                "fadogen-myapp-a1b2c3d4-mariadb11-data.volume",
                "fadogen-myapp-db.container",
                "fadogen-myapp-a1b2c3d4-redis8-data.volume",
                "fadogen-myapp-cache.container",
                "fadogen-myapp-a1b2c3d4-typesense-data.volume",
                "fadogen-myapp-typesense.container",
                "fadogen-myapp-a1b2c3d4-garageconfig-data.volume",
                "fadogen-myapp-a1b2c3d4-garagemeta-data.volume",
                "fadogen-myapp-a1b2c3d4-garage-data.volume",
                "fadogen-myapp-garage.container",
            ]
        );
        // Every one of them is a file the sweeps attribute to the project,
        // by both of the shapes they read, and the blind removal knows it.
        let blind = project_unit_file_names("myapp", "a1b2c3d4");
        for name in &names {
            assert!(file_belongs_to_project("myapp", name), "{name}");
            assert_eq!(project_slug_of_file(name), Some("myapp"), "{name}");
            assert!(blind.contains(name), "{name} escapes the blind removal");
        }
    }

    #[test]
    fn the_php_member_joins_a_shared_member_on_the_pod_loopback() {
        // Where the pod carries the service, the gateway leads to nothing:
        // the member is another container of the same network namespace.
        // Typesense keeps the `.env` port, Garage answers on its own.
        let (typesense, garage) = (typesense_member(), garage_member());
        let endpoint = SharedEndpoint {
            scheme: "http".into(),
            port: Some(3911),
            path: String::new(),
        };
        let spec = ProjectPodSpec {
            typesense: true,
            typesense_member: Some(&typesense),
            s3_endpoint: Some(&endpoint),
            garage_member: Some(&garage),
            ..windows_spec()
        };
        let unit = project_php(&spec).unwrap();
        let value = |key: &str| {
            unit.environment
                .iter()
                .find(|env| env.key == key)
                .map(|env| env.value.as_str())
        };
        assert_eq!(value("TYPESENSE_HOST"), Some("127.0.0.1"));
        assert_eq!(value("AWS_ENDPOINT"), Some("http://127.0.0.1:3900"));
        // Mailpit stays native, on the gateway.
        assert_eq!(value("MAIL_HOST"), Some("192.168.127.254"));

        // Without a gateway at all the members are still joined.
        let no_gateway = ProjectPodSpec {
            host: PodHost {
                gateway: None,
                ..spec.host.clone()
            },
            ..spec
        };
        let unit = project_php(&no_gateway).unwrap();
        assert!(
            unit.environment
                .iter()
                .any(|env| env.key == "TYPESENSE_HOST" && env.value == "127.0.0.1")
        );
    }

    #[test]
    fn a_shared_member_the_env_dropped_is_a_stale_member() {
        let stale: Vec<String> = project_stale_member_units(&spec())
            .iter()
            .map(Quadlet::file_name)
            .collect();
        for name in [
            "fadogen-myapp-typesense.container",
            "fadogen-myapp-garage.container",
            "fadogen-myapp-a1b2c3d4-typesense-data.volume",
            "fadogen-myapp-a1b2c3d4-garageconfig-data.volume",
            "fadogen-myapp-a1b2c3d4-garagemeta-data.volume",
            "fadogen-myapp-a1b2c3d4-garage-data.volume",
        ] {
            assert!(stale.contains(&name.to_string()), "{name} not removed");
        }
        // And none of them while the pod carries the members.
        let (typesense, garage) = (typesense_member(), garage_member());
        let carrying = ProjectPodSpec {
            typesense: true,
            typesense_member: Some(&typesense),
            garage_member: Some(&garage),
            ..spec()
        };
        let stale: Vec<String> = project_stale_member_units(&carrying)
            .iter()
            .map(Quadlet::file_name)
            .collect();
        assert!(
            !stale
                .iter()
                .any(|name| name.contains("typesense") || name.contains("garage")),
            "{stale:?}"
        );
    }

    /// Every Unit of `spec`, rendered, each under its file name.
    fn rendered(spec: &ProjectPodSpec) -> String {
        project_units(spec)
            .unwrap()
            .iter()
            .map(|unit| format!("# {}\n{}", unit.file_name(), unit.render()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_host_that_serves_both_native_builds_keeps_the_pod_it_had() {
        // Typesense and Garage only become members where the platform has
        // no native build of them (ADR 0025). Under the facts of macOS the
        // pod of a project that uses both is, byte for byte, the one main
        // rendered before the members existed: two files, the shared
        // services joined on the gateway.
        let endpoint = SharedEndpoint {
            scheme: "http".into(),
            port: Some(3900),
            path: String::new(),
        };
        let using_both = ProjectPodSpec {
            typesense: true,
            s3_endpoint: Some(&endpoint),
            ..spec()
        };
        let main_rendering = r##"# fadogen-myapp.pod
# FadogenProject=a1b2c3d4
[Unit]
Description=Fadogen project myapp

[Pod]
PodName=fadogen-myapp
Network=fadogen.network
PublishPort=127.0.0.1:20001:8080

[Service]
TimeoutStartSec=90

[Install]
WantedBy=default.target

# fadogen-myapp-php.container
[Unit]
Description=Fadogen project myapp PHP

[Container]
Image=docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4
ContainerName=fadogen-myapp-php
Pod=fadogen-myapp.pod
Environment="APP_BASE_DIR=/Users/dev/My Projects/myapp"
Environment="CADDY_SERVER_ROOT=\"/Users/dev/My Projects/myapp/public\""
Environment=PHP_OPCACHE_ENABLE=1
Environment=PHP_OPCACHE_VALIDATE_TIMESTAMPS=1
Environment=PHP_OPCACHE_REVALIDATE_FREQ=0
Environment=TRUSTED_PROXY=fadogen
Environment=MAIL_HOST=host.containers.internal
Environment=MAILER_DSN=smtp://host.containers.internal:1025
Environment=TYPESENSE_HOST=host.containers.internal
Environment=AWS_ENDPOINT=http://host.containers.internal:3900
Environment=PHP_DISPLAY_ERRORS=On
Environment=PHP_ERROR_REPORTING=32767
Environment=PHP_UPLOAD_MAX_FILE_SIZE=64M
Environment=PHP_POST_MAX_SIZE=64M
Environment=PHP_MEMORY_LIMIT=256M
Volume=/Users/dev/My Projects/myapp:/Users/dev/My Projects/myapp
Secret=fadogen-trusted-proxies-61ef496f46f31eee,type=mount,target=/etc/frankenphp/trusted-proxy/fadogen.caddyfile

[Service]
Restart=always
TimeoutStartSec=90
"##;
        assert_eq!(rendered(&using_both), main_rendering);
    }

    #[test]
    fn php_member_joins_the_native_reverb_directly_on_the_host_gateway() {
        // From a pod the Proxy local's name resolves to nothing, and no
        // local CA is trusted: the member broadcasts to the native server
        // itself, in plain HTTP on its own port. The browser keeps reading
        // the proxied address from the `.env`, Vite running on the host
        // (ADR 0018).
        let reverb = SharedReverb {
            port: 8080,
            scheme: "http".into(),
        };
        let broadcasting = ProjectPodSpec {
            reverb: Some(&reverb),
            ..spec()
        };
        let unit = project_php(&broadcasting).unwrap();
        for (key, value) in [
            ("REVERB_HOST", "host.containers.internal"),
            ("REVERB_PORT", "8080"),
            ("REVERB_SCHEME", "http"),
        ] {
            assert!(
                unit.environment
                    .iter()
                    .any(|env| env.key == key && env.value == value),
                "{key}"
            );
        }
        // The three credentials are constants of the single published
        // application and hold from the pod as from the host (issue #157):
        // only the address has to move.
        assert!(
            !unit
                .environment
                .iter()
                .any(|env| env.key.starts_with("REVERB_APP_"))
        );
    }

    #[test]
    fn php_member_leaves_the_shared_services_to_the_env_without_a_measured_gateway() {
        // No bench, no address: the member gets no shared-service variable
        // at all rather than one pointing nowhere, and the project's own
        // .env decides (the Container mode does not run there anyway).
        let endpoint = SharedEndpoint {
            scheme: "http".into(),
            port: Some(3900),
            path: String::new(),
        };
        let reverb = SharedReverb {
            port: 8080,
            scheme: "http".into(),
        };
        let gatewayless = ProjectPodSpec {
            host: PodHost {
                gateway: None,
                ..spec().host
            },
            typesense: true,
            s3_endpoint: Some(&endpoint),
            reverb: Some(&reverb),
            ..spec()
        };
        let unit = project_php(&gatewayless).unwrap();
        assert!(!unit.environment.iter().any(|env| {
            matches!(
                env.key.as_str(),
                "MAIL_HOST"
                    | "MAILER_DSN"
                    | "TYPESENSE_HOST"
                    | "AWS_ENDPOINT"
                    | "REVERB_HOST"
                    | "REVERB_PORT"
                    | "REVERB_SCHEME"
            )
        }));
    }

    #[test]
    fn project_php_container_renders_as_expected() {
        let unit = project_php(&spec()).expect("PHP 8.4 has a FrankenPHP image");
        assert_eq!(unit.file_name(), "fadogen-myapp-php.container");
        // The project tree is bind mounted at its host path, vendor included,
        // and the webroot env var points inside it (ADR 0014). As a pod
        // member the container publishes no port and joins no network
        // (ADR 0013), and it starts without any watcher (ADR 0018). The
        // PHP_* variables mirror the native php.ini defaults (issue #56):
        // errors on screen like a dev machine, limits from PhpConfig.
        let expected = "\
[Unit]
Description=Fadogen project myapp PHP

[Container]
Image=docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4
ContainerName=fadogen-myapp-php
Pod=fadogen-myapp.pod
Environment=\"APP_BASE_DIR=/Users/dev/My Projects/myapp\"
Environment=\"CADDY_SERVER_ROOT=\\\"/Users/dev/My Projects/myapp/public\\\"\"
Environment=PHP_OPCACHE_ENABLE=1
Environment=PHP_OPCACHE_VALIDATE_TIMESTAMPS=1
Environment=PHP_OPCACHE_REVALIDATE_FREQ=0
Environment=TRUSTED_PROXY=fadogen
Environment=MAIL_HOST=host.containers.internal
Environment=MAILER_DSN=smtp://host.containers.internal:1025
Environment=PHP_DISPLAY_ERRORS=On
Environment=PHP_ERROR_REPORTING=32767
Environment=PHP_UPLOAD_MAX_FILE_SIZE=64M
Environment=PHP_POST_MAX_SIZE=64M
Environment=PHP_MEMORY_LIMIT=256M
Volume=/Users/dev/My Projects/myapp:/Users/dev/My Projects/myapp
Secret=fadogen-trusted-proxies-61ef496f46f31eee,type=mount,target=/etc/frankenphp/trusted-proxy/fadogen.caddyfile

[Service]
Restart=always
TimeoutStartSec=90
";
        assert_eq!(unit.render(), expected);
    }

    #[test]
    fn linux_changes_the_user_the_project_mount_and_the_gateway_of_the_php_member_alone() {
        // Rootless, the default user namespace sends uid 33 to a sub-uid
        // that cannot write into the project tree, while root of the
        // container is the host user (ADR 0014). With the relabeled mount of
        // the project and the address of the pasta mapping (ADR 0025), the
        // user is all the platform changes in the member.
        let render = |spec: &ProjectPodSpec| {
            project_php(spec)
                .expect("PHP 8.4 has a FrankenPHP image")
                .render()
        };
        let (macos, linux) = (render(&spec()), render(&linux_spec()));
        let added: Vec<&str> = linux
            .lines()
            .filter(|line| !macos.lines().any(|other| other == *line))
            .collect();
        assert_eq!(
            added,
            [
                "User=0:0",
                "Environment=MAIL_HOST=169.254.1.3",
                "Environment=MAILER_DSN=smtp://169.254.1.3:1025",
                "Volume=/Users/dev/My Projects/myapp:/Users/dev/My Projects/myapp:z"
            ]
        );
        assert!(!macos.contains("User="));
    }

    #[test]
    fn linux_php_member_mounts_the_project_with_the_shared_relabel() {
        // Under SELinux the pod reads nothing of an unlabeled home
        // directory. The mount stays at the same path, and the Machine's
        // virtiofs mount takes no label (ADR 0014).
        let volume = |spec: &ProjectPodSpec| -> Vec<String> {
            project_php(spec)
                .expect("PHP 8.4 has a FrankenPHP image")
                .render()
                .lines()
                .filter(|line| line.starts_with("Volume="))
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(
            volume(&linux_spec()),
            ["Volume=/Users/dev/My Projects/myapp:/Users/dev/My Projects/myapp:z"]
        );
        assert_eq!(
            volume(&spec()),
            ["Volume=/Users/dev/My Projects/myapp:/Users/dev/My Projects/myapp"]
        );
    }

    #[test]
    fn no_unit_ever_relabels_a_mount_private() {
        // `:Z` hands the tree to the last container that mounted it, and
        // several gestures mount the same project (ADR 0014). Every Unit,
        // both platforms, stateful members included.
        let database = mariadb();
        let cache = redis();
        let mut units = fadogen_units(&spec().host.network);
        for base in [spec(), linux_spec()] {
            let spec = ProjectPodSpec {
                database: Some(&database),
                cache: Some(&cache),
                ..base
            };
            units.extend(project_units(&spec).expect("PHP 8.4 has a FrankenPHP image"));
        }
        for unit in units {
            let rendered = unit.render();
            for line in rendered.lines().filter(|line| line.starts_with("Volume=")) {
                // The last field is the option list unless it is the target,
                // an absolute path.
                let options = line
                    .rsplit(':')
                    .next()
                    .filter(|last| !last.starts_with('/'))
                    .unwrap_or_default();
                assert!(
                    !options.split(',').any(|option| option == "Z"),
                    "{}: {line}",
                    unit.file_name()
                );
            }
        }
    }

    #[test]
    fn linux_leaves_the_user_namespace_and_the_stateful_members_alone() {
        // `UserNS=keep-id` on the pod would run every member in uid 33, and
        // was set aside for it (ADR 0014): no Unit names a user namespace,
        // the pod differs from the macOS one by its network alone, and the
        // database and cache members render as they do on macOS, their named
        // volumes carrying no relabel.
        let database = mariadb();
        let cache = redis();
        let with_members = |base: ProjectPodSpec<'static>| ProjectPodSpec {
            database: Some(&database),
            cache: Some(&cache),
            ..base
        };
        let (macos, linux) = (with_members(spec()), with_members(linux_spec()));
        for unit in project_units(&linux).expect("PHP 8.4 has a FrankenPHP image") {
            assert!(!unit.render().contains("UserNS="), "{}", unit.file_name());
        }
        assert_eq!(
            project_pod(&linux).render(),
            project_pod(&macos).render().replace(
                "Network=fadogen.network",
                "Network=pasta:--map-host-loopback,169.254.1.3"
            )
        );
        let render =
            |(volume, member): (VolumeUnit, ContainerUnit)| (volume.render(), member.render());
        let linux_database = project_database(&linux).map(render).expect("a database");
        assert_eq!(
            Some(&linux_database),
            project_database(&macos).map(render).as_ref()
        );
        let linux_cache = project_cache(&linux).map(render).expect("a cache");
        assert_eq!(
            Some(&linux_cache),
            project_cache(&macos).map(render).as_ref()
        );
        assert!(!linux_database.1.contains("User="));
        assert!(!linux_cache.1.contains("User="));
    }

    #[test]
    fn php_ini_environment_derives_the_documented_image_variables() {
        // Every variable name is documented by the serversideup image; the
        // values come from the user's native settings: post_max_size synced
        // to upload_max_filesize like the native php.ini writer, errors on
        // screen with E_ALL (numeric, the image's documented format) like
        // the native dev defaults. Exactly these five, a native setting
        // without a documented image variable is never invented.
        let vars = php_ini_environment(&PhpConfig {
            upload_max_filesize: 128,
            memory_limit: 512,
        });
        let pairs: Vec<(&str, &str)> = vars
            .iter()
            .map(|var| (var.key.as_str(), var.value.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("PHP_DISPLAY_ERRORS", "On"),
                ("PHP_ERROR_REPORTING", "32767"),
                ("PHP_UPLOAD_MAX_FILE_SIZE", "128M"),
                ("PHP_POST_MAX_SIZE", "128M"),
                ("PHP_MEMORY_LIMIT", "512M"),
            ]
        );
    }

    #[test]
    fn php_member_carries_the_user_php_settings() {
        // A memory_limit raised in native mode must survive the switch to
        // container mode (issue #56): the member's Environment= carries the
        // user's values, not the image's production defaults.
        let mut spec = spec();
        spec.php_config = PhpConfig {
            upload_max_filesize: 128,
            memory_limit: 512,
        };
        let unit = project_php(&spec).expect("PHP 8.4 has a FrankenPHP image");
        let rendered = unit.render();
        for line in [
            "Environment=PHP_DISPLAY_ERRORS=On\n",
            "Environment=PHP_ERROR_REPORTING=32767\n",
            "Environment=PHP_UPLOAD_MAX_FILE_SIZE=128M\n",
            "Environment=PHP_POST_MAX_SIZE=128M\n",
            "Environment=PHP_MEMORY_LIMIT=512M\n",
        ] {
            assert!(rendered.contains(line), "missing {line:?} in:\n{rendered}");
        }
    }

    #[test]
    fn project_pod_renders_as_expected() {
        let unit = project_pod(&spec());
        assert_eq!(unit.file_name(), "fadogen-myapp.pod");
        assert_eq!(unit.service_name(), "fadogen-myapp-pod.service");
        // The pod owns the network-facing directives of the whole project: it
        // joins `fadogen.network` (which isolates the pods from the user's
        // other containers) and publishes the
        // project's allocated port to FrankenPHP's HTTP port on the host
        // loopback only, HTTP across the boundary, never FastCGI (ADR 0014).
        // The spec is switched on, so the pod carries the [Install] section
        // that makes systemd bring it back at Machine boot (ADR 0017). The
        // leading comment pins the project's persistent identity into the
        // deposited file: a later project reusing the slug must never
        // inherit this file's desired state (review of PR #63).
        let expected = "\
# FadogenProject=a1b2c3d4
[Unit]
Description=Fadogen project myapp

[Pod]
PodName=fadogen-myapp
Network=fadogen.network
PublishPort=127.0.0.1:20001:8080

[Service]
TimeoutStartSec=90

[Install]
WantedBy=default.target
";
        assert_eq!(unit.render(), expected);
    }

    #[test]
    fn project_pod_on_linux_carries_its_own_pasta_mapping() {
        // Podman refuses pasta beside a bridge, so the pod joins no network
        // Unit on a rootless Linux host: its `Network=` is the pasta mapping
        // of the host loopback, written as it is, and pasta itself listens
        // on the published port, on the host loopback only (ADR 0025).
        let expected = "\
# FadogenProject=a1b2c3d4
[Unit]
Description=Fadogen project myapp

[Pod]
PodName=fadogen-myapp
Network=pasta:--map-host-loopback,169.254.1.3
PublishPort=127.0.0.1:20001:8080

[Service]
TimeoutStartSec=90

[Install]
WantedBy=default.target
";
        assert_eq!(project_pod(&linux_spec()).render(), expected);
    }

    #[test]
    fn php_member_on_linux_joins_every_shared_service_on_the_pasta_address() {
        // The address of the pasta mapping is the gateway the member is
        // given: Mailpit for Laravel and for Symfony, Typesense, Garage and
        // Reverb all move to it, each port left to the `.env` (ADR 0025).
        let endpoint = SharedEndpoint {
            scheme: "http".into(),
            port: Some(3900),
            path: String::new(),
        };
        let reverb = SharedReverb {
            port: 8080,
            scheme: "http".into(),
        };
        let spec = ProjectPodSpec {
            typesense: true,
            s3_endpoint: Some(&endpoint),
            reverb: Some(&reverb),
            ..linux_spec()
        };
        let unit = project_php(&spec).unwrap();
        let value = |key: &str| {
            unit.environment
                .iter()
                .find(|env| env.key == key)
                .map(|env| env.value.as_str())
        };
        assert_eq!(value("MAIL_HOST"), Some("169.254.1.3"));
        assert_eq!(value("MAILER_DSN"), Some("smtp://169.254.1.3:1025"));
        assert_eq!(value("TYPESENSE_HOST"), Some("169.254.1.3"));
        assert_eq!(value("AWS_ENDPOINT"), Some("http://169.254.1.3:3900"));
        assert_eq!(value("REVERB_HOST"), Some("169.254.1.3"));
    }

    #[test]
    fn php_member_on_windows_joins_every_shared_service_on_the_gateway_address() {
        // The member is given the address, never the name: Mailpit for
        // Laravel and for Symfony, Typesense, Garage and Reverb all move to
        // it, each port left to the `.env` (ADR 0025).
        let endpoint = SharedEndpoint {
            scheme: "http".into(),
            port: Some(3900),
            path: String::new(),
        };
        let reverb = SharedReverb {
            port: 8080,
            scheme: "http".into(),
        };
        let spec = ProjectPodSpec {
            typesense: true,
            s3_endpoint: Some(&endpoint),
            reverb: Some(&reverb),
            ..windows_spec()
        };
        let unit = project_php(&spec).unwrap();
        let value = |key: &str| {
            unit.environment
                .iter()
                .find(|env| env.key == key)
                .map(|env| env.value.as_str())
        };
        assert_eq!(value("MAIL_HOST"), Some("192.168.127.254"));
        assert_eq!(value("MAILER_DSN"), Some("smtp://192.168.127.254:1025"));
        assert_eq!(value("TYPESENSE_HOST"), Some("192.168.127.254"));
        assert_eq!(value("AWS_ENDPOINT"), Some("http://192.168.127.254:3900"));
        assert_eq!(value("REVERB_HOST"), Some("192.168.127.254"));
        assert!(!unit.render().contains("host.containers.internal"));
    }

    #[test]
    fn windows_changes_the_gateway_of_the_php_member_alone() {
        // Windows runs the Machine like macOS: the pod file is the same,
        // on the shared network and with no pasta mapping, and the member
        // differs by the lines that carry the gateway (ADR 0025).
        assert_eq!(
            project_pod(&windows_spec()).render(),
            project_pod(&spec()).render()
        );
        let render = |spec: &ProjectPodSpec| {
            project_php(spec)
                .expect("PHP 8.4 has a FrankenPHP image")
                .render()
        };
        let (macos, windows) = (render(&spec()), render(&windows_spec()));
        let added: Vec<&str> = windows
            .lines()
            .filter(|line| !macos.lines().any(|other| other == *line))
            .collect();
        assert_eq!(
            added,
            [
                "Environment=MAIL_HOST=192.168.127.254",
                "Environment=MAILER_DSN=smtp://192.168.127.254:1025",
            ]
        );
        assert_eq!(windows.lines().count(), macos.lines().count());
    }

    #[test]
    fn the_pod_and_each_member_bound_their_start_explicitly() {
        // The default start timeout is the distribution's, 45 s on Fedora 42
        // and 90 s on Debian 13: written out, the same file behaves the same
        // everywhere. The volumes are oneshot services, where systemd has no
        // `TimeoutStartSec=`.
        let database = mariadb();
        let cache = redis();
        for base in [spec(), linux_spec()] {
            let spec = ProjectPodSpec {
                database: Some(&database),
                cache: Some(&cache),
                ..base
            };
            let units = project_units(&spec).expect("PHP 8.4 has a FrankenPHP image");
            assert_eq!(units.len(), 6);
            for unit in &units {
                let rendered = unit.render();
                let bounded = rendered
                    .split("\n\n")
                    .find(|section| section.starts_with("[Service]\n"))
                    .is_some_and(|section| section.lines().any(|l| l == "TimeoutStartSec=90"));
                let owes_a_bound = matches!(unit, Unit::Pod(_) | Unit::Container(_));
                assert_eq!(bounded, owes_a_bound, "{}", unit.file_name());
            }
        }
    }

    #[test]
    fn project_units_list_the_pod_before_its_members() {
        let units = project_units(&spec()).expect("PHP 8.4 has a FrankenPHP image");
        let names: Vec<String> = units.iter().map(Quadlet::file_name).collect();
        assert_eq!(names, ["fadogen-myapp.pod", "fadogen-myapp-php.container"]);
    }

    #[test]
    fn project_units_refuse_a_php_version_without_frankenphp_image() {
        let mut spec = spec();
        spec.php_version = "8.2";
        assert_eq!(project_units(&spec), None);
    }

    #[test]
    fn fadogen_network_unit_renders_as_expected() {
        let unit = fadogen_network();
        assert_eq!(unit.file_name(), "fadogen.network");
        assert_eq!(
            unit.render(),
            "[Unit]\nDescription=Fadogen network\n\n[Network]\nNetworkName=fadogen\nOptions=isolate=strict\n"
        );
    }

    /// Directives documented in `podman-systemd.unit(5)` of Podman 5.4.0
    /// (`docs/source/markdown/podman-systemd.unit.5.md` at tag v5.4.0), plus
    /// the plain systemd sections Quadlet passes through, whatever the type
    /// of the file: the generator starts from a copy of the whole file and
    /// renames the type section alone, a `.pod` included (`ConvertPod`,
    /// `pkg/systemd/quadlet/quadlet.go`). Anything outside this list would
    /// only be read by a newer Podman, which ADR 0004 forbids.
    fn podman_5_4_directives() -> HashMap<&'static str, &'static [&'static str]> {
        HashMap::from([
            ("[Unit]", &["Description", "After", "Requires", "Wants"][..]),
            (
                "[Container]",
                &[
                    "AddCapability",
                    "AddDevice",
                    "AddHost",
                    "Annotation",
                    "AutoUpdate",
                    "CgroupsMode",
                    "ContainerName",
                    "ContainersConfModule",
                    "DNS",
                    "DNSOption",
                    "DNSSearch",
                    "DropCapability",
                    "Entrypoint",
                    "Environment",
                    "EnvironmentFile",
                    "EnvironmentHost",
                    "Exec",
                    "ExposeHostPort",
                    "GIDMap",
                    "GlobalArgs",
                    "Group",
                    "GroupAdd",
                    "HealthCmd",
                    "HealthInterval",
                    "HealthLogDestination",
                    "HealthMaxLogCount",
                    "HealthMaxLogSize",
                    "HealthOnFailure",
                    "HealthRetries",
                    "HealthStartPeriod",
                    "HealthStartupCmd",
                    "HealthStartupInterval",
                    "HealthStartupRetries",
                    "HealthStartupSuccess",
                    "HealthStartupTimeout",
                    "HealthTimeout",
                    "HostName",
                    "Image",
                    "IP",
                    "IP6",
                    "Label",
                    "LogDriver",
                    "LogOpt",
                    "Mask",
                    "Mount",
                    "Network",
                    "NetworkAlias",
                    "NoNewPrivileges",
                    "Notify",
                    "PidsLimit",
                    "Pod",
                    "PodmanArgs",
                    "PublishPort",
                    "Pull",
                    "ReadOnly",
                    "ReadOnlyTmpfs",
                    "Rootfs",
                    "RunInit",
                    "SeccompProfile",
                    "Secret",
                    "SecurityLabelDisable",
                    "SecurityLabelFileType",
                    "SecurityLabelLevel",
                    "SecurityLabelNested",
                    "SecurityLabelType",
                    "ShmSize",
                    "StartWithPod",
                    "StopSignal",
                    "StopTimeout",
                    "SubGIDMap",
                    "SubUIDMap",
                    "Sysctl",
                    "Timezone",
                    "Tmpfs",
                    "UIDMap",
                    "Ulimit",
                    "Unmask",
                    "User",
                    "UserNS",
                    "Volume",
                    "WorkingDir",
                ][..],
            ),
            (
                "[Pod]",
                &[
                    "AddHost",
                    "ContainersConfModule",
                    "DNS",
                    "DNSOption",
                    "DNSSearch",
                    "GIDMap",
                    "GlobalArgs",
                    "IP",
                    "IP6",
                    "Network",
                    "NetworkAlias",
                    "PodmanArgs",
                    "PodName",
                    "PublishPort",
                    "ServiceName",
                    "ShmSize",
                    "SubGIDMap",
                    "SubUIDMap",
                    "UIDMap",
                    "UserNS",
                    "Volume",
                ][..],
            ),
            (
                "[Network]",
                &[
                    "ContainersConfModule",
                    "DisableDNS",
                    "DNS",
                    "Driver",
                    "Gateway",
                    "GlobalArgs",
                    "Internal",
                    "IPAMDriver",
                    "IPRange",
                    "IPv6",
                    "Label",
                    "NetworkName",
                    "Options",
                    "PodmanArgs",
                    "Subnet",
                ][..],
            ),
            (
                "[Volume]",
                &[
                    "ContainersConfModule",
                    "Copy",
                    "Device",
                    "Driver",
                    "GlobalArgs",
                    "Group",
                    "Image",
                    "Label",
                    "Options",
                    "PodmanArgs",
                    "Type",
                    "User",
                    "VolumeName",
                ][..],
            ),
            ("[Service]", &["Restart", "TimeoutStartSec"][..]),
            ("[Install]", &["WantedBy", "RequiredBy", "Alias"][..]),
        ])
    }

    /// Asserts every section and directive of `unit` is in the Podman 5.4
    /// whitelist. The whitelist is entirely `'static`, so it is built once
    /// for all units and tests.
    fn assert_podman_5_4_vocabulary(unit: &Unit) {
        static ALLOWED: std::sync::LazyLock<HashMap<&'static str, &'static [&'static str]>> =
            std::sync::LazyLock::new(podman_5_4_directives);
        let allowed = &*ALLOWED;
        let rendered = unit.render();
        let mut section = None;
        for line in rendered.lines() {
            if line.is_empty() {
                continue;
            }
            // Comments are inert for systemd and the Quadlet generator
            // (the pod's identity line rides in one).
            if line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') {
                section = Some(line);
                assert!(
                    allowed.contains_key(line),
                    "{}: unknown section {line}",
                    unit.file_name()
                );
                continue;
            }
            let section = section.expect("directive before any section");
            let (key, _) = line
                .split_once('=')
                .unwrap_or_else(|| panic!("{}: malformed line {line}", unit.file_name()));
            assert!(
                allowed[section].contains(&key),
                "{}: {key}= in {section} is not a Podman 5.4 directive",
                unit.file_name()
            );
        }
    }

    #[test]
    fn no_unit_ever_emits_autoupdate_or_an_explicit_pull() {
        // ADR 0015: `AutoUpdate=` is never emitted (podman-auto-update
        // compares digests of one tag, inoperative on pinned tags), and
        // `Pull=` stays at Quadlet's `missing` default, the safety net
        // under the explicit pre-pull, harmless on an immutable tag.
        let database = mariadb();
        let cache = redis();
        let mut spec = spec();
        spec.database = Some(&database);
        spec.cache = Some(&cache);
        let mut units = fadogen_units(&spec.host.network);
        units.extend(project_units(&spec).expect("PHP 8.4 has a FrankenPHP image"));
        for unit in units {
            let rendered = unit.render();
            for line in rendered.lines() {
                assert!(
                    !line.starts_with("AutoUpdate=") && !line.starts_with("Pull="),
                    "{}: {line} must not be emitted (ADR 0015)",
                    unit.file_name()
                );
            }
        }
    }

    #[test]
    fn delivered_units_only_use_podman_5_4_directives() {
        for unit in fadogen_units(&spec().host.network) {
            assert_podman_5_4_vocabulary(&unit);
        }
    }

    #[test]
    fn project_units_only_use_podman_5_4_directives() {
        // Both desired states: the [Install] section only exists on the
        // switched-on rendering, so each variant exercises its own shape.
        // The stateful members ride along so their directives (Exec, named
        // volumes) are checked too.
        let database = mariadb();
        let cache = redis();
        // Both platforms too: the Linux member adds its user, and its mount
        // option `z` is in the `--volume` list of podman-run(1) at v5.4.0.
        for (enabled, base) in [
            (true, spec()),
            (false, spec()),
            (true, linux_spec()),
            (false, linux_spec()),
        ] {
            let spec = ProjectPodSpec {
                enabled,
                database: Some(&database),
                cache: Some(&cache),
                ..base
            };
            for unit in project_units(&spec).expect("PHP 8.4 has a FrankenPHP image") {
                assert_podman_5_4_vocabulary(&unit);
            }
        }
    }
}
