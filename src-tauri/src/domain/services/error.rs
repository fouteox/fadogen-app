use thiserror::Error;

#[derive(Debug, Error)]
pub enum ServiceError {
    #[error(transparent)]
    Infra(#[from] crate::infra::error::InfraError),

    #[error("Port {port} is already in use by {process_info}")]
    PortInUse { port: u16, process_info: String },
    #[error(
        "Port {port} is already in use by {process_info}. To stop the {service} service and disable automatic startup, run `{command}`."
    )]
    PortManaged {
        port: u16,
        process_info: String,
        service: &'static str,
        command: String,
    },
    #[error(
        "Port {port} is already in use by {process_info}. Use `{command}` to find the container and stop it, or quit {service}."
    )]
    PortPublished {
        port: u16,
        process_info: String,
        service: &'static str,
        command: String,
    },
    /// Under Windows, the System process holds the port, most often for
    /// HTTP.sys, while programs known to serve through HTTP.sys run. Nothing
    /// tells which of them registered this port, so they are named as what
    /// runs, never as its holder.
    #[error(
        "Port {port} is held by Windows itself, the System process. Most often that is HTTP.sys, the HTTP server of Windows, listening for another program; of the programs known to serve through it, this computer runs {programs}. `netsh http show servicestate view=requestq` lists the address each program registered with it"
    )]
    PortHeldBySystemWithHttpSysClients { port: u16, programs: String },
    /// Under Windows, the System process holds the port, most often for
    /// HTTP.sys, and no program known to serve through it runs.
    #[error(
        "Port {port} is held by Windows itself, the System process. Most often that is HTTP.sys, the HTTP server of Windows, listening for another program. `netsh http show servicestate view=requestq` lists the address each program registered with it"
    )]
    PortHeldBySystem { port: u16 },
    #[error("Service not found: {0}")]
    NotFound(String),
    #[error("Service {0} is already running")]
    AlreadyRunning(String),
    #[error("Service {0} is not running")]
    NotRunning(String),
    #[error("Service initialization failed: {0}")]
    InitFailed(String),
    /// The dynamic loader refused to start the service: a shared library it
    /// links against is absent from this system.
    #[error("{service} cannot start: the shared library {library} is missing from this system")]
    MissingSharedLibrary { service: String, library: String },
    #[error("Podman is not installed")]
    PodmanNotInstalled,
    #[error(
        "WSL 2 is not available on this computer; run `{command}` yourself in an administrator terminal"
    )]
    WslUnavailable { command: String },
    #[error("Podman {version} is too old, {minimum} or later is required")]
    PodmanTooOld { version: String, minimum: String },
    /// A service Fadogen runs on the default PHP needs a later one.
    #[error("{service} needs PHP {minimum} or later, and the default version is PHP {version}")]
    DefaultPhpTooOld {
        service: String,
        version: String,
        minimum: String,
    },
    #[error(
        "Container mode is only available on Linux, on Windows x64 and on macOS with Apple silicon"
    )]
    ContainerModeUnsupportedPlatform,
    #[error("Podman could not be probed: {0}")]
    PodmanProbeFailed(String),
    /// Named before a project enters the Container mode: nothing would start
    /// its pod.
    #[error("The systemd of your session does not answer: {0}")]
    UserSystemdUnavailable(String),
    #[error("systemd does not find the Quadlet generator of Podman")]
    QuadletGeneratorMissing,
    #[error("WSL could not be probed: {0}")]
    WslProbeFailed(String),
    #[error("The Podman Machine is unavailable: {0}")]
    MachineUnavailable(String),
    #[error(
        "The default Podman Machine does not exist; switch a project back to Container mode to create it"
    )]
    MachineAbsent,
    #[error(
        "The Podman Machine did not finish starting within 5 minutes; if it was cut off during its first boot, remove it with `podman machine rm -f` and switch a project to Container mode to create it again"
    )]
    MachineStartTimedOut,
    #[error(
        "The Podman Machine reads running but refuses every command: {0}; remove it with `podman machine rm -f` and switch a project to Container mode to create it again"
    )]
    MachineUnreachable(String),
    #[error("Unit {name} failed: {detail}")]
    UnitFailed { name: String, detail: String },
    #[error("Pulling image {reference} failed: {detail}")]
    ImagePullFailed { reference: String, detail: String },
    #[error(
        "No FrankenPHP image exists for PHP {version}: project {name} cannot run in Container mode"
    )]
    NoFrankenphpImage { name: String, version: String },
    #[error(
        "No FrankenPHP image exists for PHP {version}: it cannot be the default version in Container mode"
    )]
    NoFrankenphpImageForDefault { version: String },
    #[error(
        "No image is pinned for {service} {version}: project {name} cannot run in Container mode"
    )]
    NoDatastoreImage {
        name: String,
        service: String,
        version: String,
    },
    #[error("the gesture was superseded by a newer one; the latest state stands")]
    GestureSuperseded,
    #[error(
        "Coming back to the Native mode needs services this machine does not run yet; validate the plan first"
    )]
    NativePlanNotAccepted,
    #[error(
        "PHP {version} has no native build on this system: the project stays in the Container mode"
    )]
    PhpUnavailableNatively { version: String },
    #[error(
        "PHP {version} is past its end of life and has no native build to install: the project stays in the Container mode"
    )]
    PhpEndOfLifeNatively { version: String },
    #[error("A container could not write through the shared mount at {path}: {detail}")]
    WriteProbeFailed { path: String, detail: String },
    /// The project tree has no name inside the Machine: under Windows only
    /// a path on a drive letter is reachable there, below `/mnt/`.
    #[error("The project path {path} has no name inside the Machine: {detail}")]
    UntranslatablePath { path: String, detail: String },
    /// A project's data could not follow it across its mode switch
    /// (ADR 0025). The source side was only ever read, so it still holds
    /// everything; the target has been reloaded from the backup this
    /// gesture took, unless the detail says otherwise.
    #[error("The data of {name} could not be copied: {detail}")]
    DataCopyFailed { name: String, detail: String },
    /// A project's native PostgreSQL database carries extensions only a
    /// superuser can create, which the load into the pod, run under the
    /// owner role, would be refused (#169). The copy is refused before the
    /// target is touched, and the developer is told which ones to drop
    /// (issue #309).
    #[error(
        "The data of {name} was not copied: its native database uses extensions only a superuser can create, {}. Drop them from the native database, then relaunch the app or switch the project again",
        .extensions.join(", ")
    )]
    UntrustedPostgresExtensions {
        name: String,
        extensions: Vec<String>,
    },
    /// A project's Laravel schema dump could not be loaded into its empty
    /// database member (issue #153). The database is left without a table,
    /// so the next gesture, or the next launch, loads it again.
    #[error("The schema dump of {name} could not be loaded: {detail}")]
    SchemaLoadFailed { name: String, detail: String },
    /// The token saying a member is owed the project's data could not be
    /// written, so the entry into the Container mode is refused before the
    /// mode is, which the project keeps (ADR 0025).
    #[error(
        "The copy-due token of {name} could not be written, the project keeps its mode: {detail}"
    )]
    CopyDueTokenNotWritten { name: String, detail: String },
    /// A cache the framework compiled with absolute paths could not be
    /// purged while the project tree changes its name between the host and
    /// the Machine, so the switch stops before the arriving side serves the
    /// project, which keeps its mode (ADR 0014).
    #[error("The cache at {path} could not be purged, the project keeps its mode: {detail}")]
    PathCachesNotPurged { path: String, detail: String },
    #[error(
        "A project in Container mode cannot open a local tunnel; tunnels will come with the projects in containers"
    )]
    TunnelUnavailableInContainerMode,
    #[error("Tunnel already active for project {0}")]
    TunnelAlreadyActive(String),
    #[error("Tunnel startup timed out")]
    TunnelTimeout,
    #[error("Tunnel startup failed: {0}")]
    TunnelStartFailed(String),
    #[error("cloudflared binary not found")]
    CloudflaredNotFound,
    #[error("Config generation failed: {0}")]
    ConfigGeneration(String),
    #[error("PKI error: {0}")]
    Pki(String),
    /// No `pkexec` to ask for the rights the trust of the local authority
    /// needs: `command` does the same through `sudo`.
    #[cfg(any(target_os = "linux", test))]
    #[error(
        "pkexec was not found, so Fadogen cannot ask for the rights to trust its local certificate authority; install polkit, or run `{command}` yourself in a terminal"
    )]
    PkexecNotFound { command: String },
    #[cfg(any(target_os = "linux", all(unix, test)))]
    #[error("getcap was not found, the port-binding capability of Caddy could not be read")]
    CapabilityToolNotFound,
    #[cfg(any(target_os = "linux", all(unix, test)))]
    #[error("The port-binding capability of Caddy could not be read: {0}")]
    CapabilityUnreadable(String),
    /// The FrankenPHP of a PHP version could not be read from the catalogue
    /// or downloaded.
    #[error("The FrankenPHP of PHP {version} could not be downloaded: {detail}")]
    FrankenphpDownloadFailed { version: String, detail: String },
    /// The archive downloaded for the FrankenPHP of a PHP version differs
    /// from the digest its catalogue publishes, and was not installed.
    #[error(
        "The FrankenPHP downloaded for PHP {version} does not match the digest of its catalogue, so it was not installed"
    )]
    FrankenphpDigestMismatch { version: String },
    /// The Caddyfile stub of the project's Octane lacks a line Fadogen
    /// renders around: `{$CADDY_GLOBAL_OPTIONS}`, after which the server is
    /// bound to the loopback, or the global `frankenphp` block (ADR 0028).
    #[error(
        "The Caddyfile of Octane at {path} has no {{$CADDY_GLOBAL_OPTIONS}} line or no frankenphp block, so its server cannot be kept on the loopback"
    )]
    OctaneCaddyfileUnusable { path: String },
    /// The native Octane server of a project exited or stayed silent while
    /// it started, with the last lines it printed.
    #[error("The Octane server of {name} did not start: {detail}")]
    NativeOctaneFailed { name: String, detail: String },
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    /// A `garage bucket` command the node refused, with what it wrote on stderr.
    #[error("garage bucket {command} failed: {detail}")]
    GarageBucketFailed { command: String, detail: String },
    // A bucket name the developer typed breaks a naming rule, refused before
    // it reaches the Garage CLI: one variant per rule, so the page says which.
    #[error("The bucket name {name} must be 3 to 63 characters long")]
    BucketNameLength { name: String },
    #[error("The bucket name {name} may only hold lowercase letters, digits, periods and hyphens")]
    BucketNameCharacters { name: String },
    #[error("The bucket name {name} must begin and end with a letter or a digit")]
    BucketNameEdges { name: String },
    #[error("The bucket name {name} must not hold two periods in a row")]
    BucketNameAdjacentPeriods { name: String },
    #[error("The bucket name {name} must not be formatted as an IP address")]
    BucketNameIpAddress { name: String },
    #[error("No part of the bucket name {name} may begin with xn--")]
    BucketNamePunycode { name: String },
    #[error("The bucket name {name} must not begin with sthree- nor amzn-s3-demo-")]
    BucketNameReservedPrefix { name: String },
    #[error("The bucket name {name} ends with a suffix S3 reserves")]
    BucketNameReservedSuffix { name: String },
    #[error("{service} version {version} not found")]
    VersionNotFound {
        service: &'static str,
        version: String,
    },
    #[error("{0} is already installed")]
    AlreadyInstalled(String),
    #[error("{0} metadata unavailable")]
    MetadataUnavailable(String),
    #[error("{0} is not installed")]
    NotInstalled(String),
    #[error(transparent)]
    Project(#[from] crate::domain::projects::error::ProjectError),
    #[error("Shell error: {0}")]
    Shell(String),
}

impl ServiceError {
    pub fn is_already_running(&self) -> bool {
        matches!(self, Self::AlreadyRunning(_))
    }
}

impl From<sqlx::Error> for ServiceError {
    fn from(e: sqlx::Error) -> Self {
        Self::Infra(e.into())
    }
}

impl From<std::io::Error> for ServiceError {
    fn from(e: std::io::Error) -> Self {
        Self::Infra(e.into())
    }
}

/// A value a script cannot carry is input the app refuses, like any other
/// it could not hand on intact.
impl From<crate::shared::shell::NulInValue> for ServiceError {
    fn from(e: crate::shared::shell::NulInValue) -> Self {
        Self::InvalidInput(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, ServiceError>;
