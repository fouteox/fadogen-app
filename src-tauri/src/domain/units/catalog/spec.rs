use super::{ContainerUser, MountRelabel, PhpConfig, PinnedImage, PodNetwork};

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
    /// Whether the `.env` connects through a URL that does not reach the
    /// member as written: a foreign host, or a Unix socket.
    pub foreign_url: bool,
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
    pub server: crate::domain::projects::server::ProjectServer,
    /// The image selected when resolving the project.
    pub application_image: PinnedImage,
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
