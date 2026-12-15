use serde::Serialize;
use serde::ser::SerializeStruct;
use thiserror::Error;

use crate::domain::dns01::binding::Dns01Error;
use crate::domain::dns01::derivation::Dns01Refusal;
use crate::domain::dns01::provider::UnservedReason;
use crate::domain::identity::error::IdentityError;
use crate::domain::integrations::error::IntegrationError;
use crate::domain::projects::error::ProjectError;
use crate::domain::servers::error::ServerError;
use crate::domain::services::error::ServiceError;
use crate::domain::teams::error::TeamError;
use crate::infra::error::InfraError;

#[derive(Debug, Error)]
pub enum AppError {
    #[error(transparent)]
    Infra(#[from] InfraError),
    #[error(transparent)]
    Service(#[from] ServiceError),
    #[error(transparent)]
    Team(#[from] TeamError),
    #[error(transparent)]
    Identity(#[from] IdentityError),
    #[error(transparent)]
    Integration(#[from] IntegrationError),
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error(transparent)]
    Server(#[from] ServerError),
    #[error(transparent)]
    Dns01(#[from] Dns01Error),
}

impl From<crate::domain::servers::deployment::shared::SiteLinkError> for AppError {
    fn from(e: crate::domain::servers::deployment::shared::SiteLinkError) -> Self {
        use crate::domain::servers::deployment::shared::SiteLinkError;
        match e {
            SiteLinkError::Team(e) => e.into(),
            SiteLinkError::Dns01(e) => e.into(),
        }
    }
}

// Shorthand conversions so `?` works from sqlx::Error / std::io::Error
// directly to AppError without intermediate domain errors.
impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        Self::Infra(e.into())
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        Self::Infra(e.into())
    }
}

impl From<sqlx::migrate::MigrateError> for AppError {
    fn from(e: sqlx::migrate::MigrateError) -> Self {
        Self::Infra(e.into())
    }
}

/// Structured error args for frontend consumption.
#[derive(Serialize, specta::Type)]
#[serde(untagged)]
pub(crate) enum ErrorArgs {
    PortInUse {
        port: u16,
        #[serde(rename = "processInfo")]
        process_info: String,
    },
    ManagedPort {
        port: u16,
        #[serde(rename = "processInfo")]
        process_info: String,
        service: String,
        command: String,
    },
    PortPrograms {
        port: u16,
        programs: String,
    },
    Port {
        port: u16,
    },
    Id {
        id: String,
    },
    Path {
        path: String,
    },
    Name {
        name: String,
    },
    Detail {
        detail: String,
    },
    ServiceVersion {
        service: String,
        version: String,
    },
    ServiceLibrary {
        service: String,
        library: String,
    },
    VersionMinimum {
        version: String,
        minimum: String,
    },
    PortRange {
        start: u16,
        end: u16,
    },
    PublicKey {
        #[serde(rename = "publicKey")]
        public_key: String,
    },
    Action {
        action: String,
    },
    Command {
        command: String,
    },
    StepDetail {
        step: String,
        detail: String,
    },
    CommandDetail {
        command: String,
        detail: String,
    },
    NameDetail {
        name: String,
        detail: String,
    },
    NameVersion {
        name: String,
        version: String,
    },
    NameServiceVersion {
        name: String,
        service: String,
        version: String,
    },
    NameExtensions {
        name: String,
        extensions: String,
    },
    Version {
        version: String,
    },
    VersionDetail {
        version: String,
        detail: String,
    },
    PathDetail {
        path: String,
        detail: String,
    },
    ZoneHost {
        zone: String,
        host: String,
    },
    ZoneNameservers {
        zone: String,
        nameservers: String,
    },
    ProviderZone {
        provider: String,
        zone: String,
    },
    None {},
}

/// Returns `(kind, message_template, args)` for frontend serialization.
///
/// Implemented on each domain error to keep serialization knowledge close to
/// the error definitions while avoiding Serde as a domain dependency.
trait ErrorInfo {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs);
}

impl ErrorInfo for InfraError {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Database(e) => (
                "database",
                "Database error: {{detail}}",
                ErrorArgs::Detail {
                    detail: e.to_string(),
                },
            ),
            Self::Migration(e) => (
                "migration",
                "Database migration failed: {{detail}}",
                ErrorArgs::Detail {
                    detail: e.to_string(),
                },
            ),
            Self::Io(e) => (
                "io",
                "I/O error: {{detail}}",
                ErrorArgs::Detail {
                    detail: e.to_string(),
                },
            ),
            Self::Path(d) => (
                "path",
                "Path error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Download(d) => (
                "download",
                "Download error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::NotFound(url) => (
                "downloadNotFound",
                "Nothing published at {{path}}",
                ErrorArgs::Path { path: url.clone() },
            ),
            Self::InUse(path) => (
                "inUse",
                "A program outside Fadogen holds {{path}}: close it, then try again",
                ErrorArgs::Path { path: path.clone() },
            ),
            Self::Keyring(d) => (
                "keyring",
                "Keyring error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Ssh(d) => (
                "ssh",
                "SSH error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
        }
    }
}

impl ErrorInfo for ServiceError {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Infra(e) => e.error_info(),
            Self::PortInUse { port, process_info } => (
                "portInUse",
                "Port {{port}} is already in use by {{processInfo}}",
                ErrorArgs::PortInUse {
                    port: *port,
                    process_info: process_info.clone(),
                },
            ),
            Self::PortManaged {
                port,
                process_info,
                service,
                command,
            } => (
                "portManaged",
                "Port {{port}} is already in use by {{processInfo}}. To stop the {{service}} service and disable automatic startup, run `{{command}}`.",
                ErrorArgs::ManagedPort {
                    port: *port,
                    process_info: process_info.clone(),
                    service: (*service).into(),
                    command: command.clone(),
                },
            ),
            Self::PortPublished {
                port,
                process_info,
                service,
                command,
            } => (
                "portPublished",
                "Port {{port}} is already in use by {{processInfo}}. Use `{{command}}` to find the container and stop it, or quit {{service}}.",
                ErrorArgs::ManagedPort {
                    port: *port,
                    process_info: process_info.clone(),
                    service: (*service).into(),
                    command: command.clone(),
                },
            ),
            Self::PortHeldBySystemWithHttpSysClients { port, programs } => (
                "portHeldBySystemWithHttpSysClients",
                "Port {{port}} is held by Windows itself, the System process. Most often that is HTTP.sys, the HTTP server of Windows, listening for another program; of the programs known to serve through it, this computer runs {{programs}}. `netsh http show servicestate view=requestq` lists the address each program registered with it",
                ErrorArgs::PortPrograms {
                    port: *port,
                    programs: programs.clone(),
                },
            ),
            Self::PortHeldBySystem { port } => (
                "portHeldBySystem",
                "Port {{port}} is held by Windows itself, the System process. Most often that is HTTP.sys, the HTTP server of Windows, listening for another program. `netsh http show servicestate view=requestq` lists the address each program registered with it",
                ErrorArgs::Port { port: *port },
            ),
            Self::NotFound(id) => (
                "serviceNotFound",
                "Service not found: {{id}}",
                ErrorArgs::Id { id: id.clone() },
            ),
            Self::AlreadyRunning(id) => (
                "serviceAlreadyRunning",
                "Service {{id}} is already running",
                ErrorArgs::Id { id: id.clone() },
            ),
            Self::NotRunning(id) => (
                "serviceNotRunning",
                "Service {{id}} is not running",
                ErrorArgs::Id { id: id.clone() },
            ),
            Self::InitFailed(d) => (
                "serviceInitFailed",
                "Service initialization failed: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::MissingSharedLibrary { service, library } => (
                "missingSharedLibrary",
                "{{service}} cannot start: the shared library {{library}} is missing from this system",
                ErrorArgs::ServiceLibrary {
                    service: service.clone(),
                    library: library.clone(),
                },
            ),
            Self::PodmanNotInstalled => (
                "podmanNotInstalled",
                "Podman is not installed",
                ErrorArgs::None {},
            ),
            Self::WslUnavailable { command } => (
                "wslUnavailable",
                "WSL 2 is not available on this computer; run `{{command}}` yourself in an administrator terminal",
                ErrorArgs::Command {
                    command: command.clone(),
                },
            ),
            Self::PodmanTooOld { version, minimum } => (
                "podmanTooOld",
                "Podman {{version}} is too old, {{minimum}} or later is required",
                ErrorArgs::VersionMinimum {
                    version: version.clone(),
                    minimum: minimum.clone(),
                },
            ),
            Self::ContainerModeUnsupportedPlatform => (
                "containerModeUnsupportedPlatform",
                "Container mode is only available on Linux, on Windows x64 and on macOS with Apple silicon",
                ErrorArgs::None {},
            ),
            Self::WslProbeFailed(d) => (
                "wslProbeFailed",
                "WSL could not be probed: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::PodmanProbeFailed(d) => (
                "podmanProbeFailed",
                "Podman could not be probed: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::MachineUnavailable(d) => (
                "machineUnavailable",
                "The Podman Machine is unavailable: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::MachineAbsent => (
                "machineAbsent",
                "The default Podman Machine does not exist; switch a project back to Container mode to create it",
                ErrorArgs::None {},
            ),
            Self::MachineStartTimedOut => (
                "machineStartTimedOut",
                "The Podman Machine did not finish starting within 5 minutes; if it was cut off during its first boot, remove it with `podman machine rm -f` and switch a project to Container mode to create it again",
                ErrorArgs::None {},
            ),
            Self::MachineUnreachable(d) => (
                "machineUnreachable",
                "The Podman Machine reads running but refuses every command: {{detail}}; remove it with `podman machine rm -f` and switch a project to Container mode to create it again",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::UnitFailed { name, detail } => (
                "unitFailed",
                "Unit {{name}} failed: {{detail}}",
                ErrorArgs::NameDetail {
                    name: name.clone(),
                    detail: detail.clone(),
                },
            ),
            Self::ImagePullFailed { reference, detail } => (
                "imagePullFailed",
                "Pulling image {{name}} failed: {{detail}}",
                ErrorArgs::NameDetail {
                    name: reference.clone(),
                    detail: detail.clone(),
                },
            ),
            Self::NoFrankenphpImage { name, version } => (
                "noFrankenphpImage",
                "No FrankenPHP image exists for PHP {{version}}: project {{name}} cannot run in Container mode",
                ErrorArgs::NameVersion {
                    name: name.clone(),
                    version: version.clone(),
                },
            ),
            Self::NoDatastoreImage {
                name,
                service,
                version,
            } => (
                "noDatastoreImage",
                "No image is pinned for {{service}} {{version}}: project {{name}} cannot run in Container mode",
                ErrorArgs::NameServiceVersion {
                    name: name.clone(),
                    service: service.clone(),
                    version: version.clone(),
                },
            ),
            Self::NoFrankenphpImageForDefault { version } => (
                "noFrankenphpImageForDefault",
                "No FrankenPHP image exists for PHP {{version}}: it cannot be the default version in Container mode",
                ErrorArgs::Version {
                    version: version.clone(),
                },
            ),
            Self::GestureSuperseded => (
                "gestureSuperseded",
                "The gesture was superseded by a newer one; the latest state stands",
                ErrorArgs::None {},
            ),
            Self::NativePlanNotAccepted => (
                "nativePlanNotAccepted",
                "Coming back to the Native mode needs services this machine does not run yet; validate the plan first",
                ErrorArgs::None {},
            ),
            Self::PhpUnavailableNatively { version } => (
                "phpUnavailableNatively",
                "PHP {{version}} has no native build on this system: the project stays in the Container mode",
                ErrorArgs::Version {
                    version: version.clone(),
                },
            ),
            Self::PhpEndOfLifeNatively { version } => (
                "phpEndOfLifeNatively",
                "PHP {{version}} is past its end of life and has no native build to install: the project stays in the Container mode",
                ErrorArgs::Version {
                    version: version.clone(),
                },
            ),
            Self::DataCopyFailed { name, detail } => (
                "dataCopyFailed",
                "The data of {{name}} could not be copied: {{detail}}",
                ErrorArgs::NameDetail {
                    name: name.clone(),
                    detail: detail.clone(),
                },
            ),
            Self::UntrustedPostgresExtensions { name, extensions } => (
                "untrustedPostgresExtensions",
                "The data of {{name}} was not copied: its native database uses extensions only a superuser can create, {{extensions}}. Drop them from the native database, then relaunch the app or switch the project again",
                ErrorArgs::NameExtensions {
                    name: name.clone(),
                    extensions: extensions.join(", "),
                },
            ),
            Self::SchemaLoadFailed { name, detail } => (
                "schemaLoadFailed",
                "The schema dump of {{name}} could not be loaded: {{detail}}",
                ErrorArgs::NameDetail {
                    name: name.clone(),
                    detail: detail.clone(),
                },
            ),
            Self::CopyDueTokenNotWritten { name, detail } => (
                "copyDueTokenNotWritten",
                "The copy-due token of {{name}} could not be written, the project keeps its mode: {{detail}}",
                ErrorArgs::NameDetail {
                    name: name.clone(),
                    detail: detail.clone(),
                },
            ),
            Self::PathCachesNotPurged { path, detail } => (
                "pathCachesNotPurged",
                "The cache at {{path}} could not be purged, the project keeps its mode: {{detail}}",
                ErrorArgs::PathDetail {
                    path: path.clone(),
                    detail: detail.clone(),
                },
            ),
            Self::WriteProbeFailed { path, detail } => (
                "writeProbeFailed",
                "A container could not write through the shared mount at {{path}}: {{detail}}",
                ErrorArgs::PathDetail {
                    path: path.clone(),
                    detail: detail.clone(),
                },
            ),
            Self::UntranslatablePath { path, detail } => (
                "untranslatablePath",
                "The project path {{path}} has no name inside the Machine: {{detail}}",
                ErrorArgs::PathDetail {
                    path: path.clone(),
                    detail: detail.clone(),
                },
            ),
            Self::TunnelUnavailableInContainerMode => (
                "tunnelUnavailableInContainerMode",
                "A project in Container mode cannot open a local tunnel; tunnels will come with the projects in containers",
                ErrorArgs::None {},
            ),
            Self::TunnelAlreadyActive(id) => (
                "tunnelAlreadyActive",
                "Tunnel already active for project {{id}}",
                ErrorArgs::Id { id: id.clone() },
            ),
            Self::TunnelTimeout => (
                "tunnelTimeout",
                "Tunnel startup timed out",
                ErrorArgs::None {},
            ),
            Self::TunnelStartFailed(d) => (
                "tunnelStartFailed",
                "Tunnel startup failed: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::CloudflaredNotFound => (
                "cloudflaredNotFound",
                "cloudflared binary not found",
                ErrorArgs::None {},
            ),
            Self::ConfigGeneration(d) => (
                "configGeneration",
                "Config generation failed: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Pki(d) => (
                "pki",
                "PKI error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::PkexecNotFound { command } => (
                "pkexecNotFound",
                "pkexec was not found, so Fadogen cannot ask for the rights to trust its local certificate authority; install polkit, or run `{{command}}` yourself in a terminal",
                ErrorArgs::Command {
                    command: command.clone(),
                },
            ),
            Self::CapabilityToolNotFound => (
                "capabilityToolNotFound",
                "getcap was not found, the port-binding capability of Caddy could not be read",
                ErrorArgs::None {},
            ),
            Self::CapabilityUnreadable(d) => (
                "capabilityUnreadable",
                "The port-binding capability of Caddy could not be read: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::FrankenphpDownloadFailed { version, detail } => (
                "frankenphpDownloadFailed",
                "The FrankenPHP of PHP {{version}} could not be downloaded: {{detail}}",
                ErrorArgs::VersionDetail {
                    version: version.clone(),
                    detail: detail.clone(),
                },
            ),
            Self::FrankenphpDigestMismatch { version } => (
                "frankenphpDigestMismatch",
                "The FrankenPHP downloaded for PHP {{version}} does not match the digest of its catalogue, so it was not installed",
                ErrorArgs::Version {
                    version: version.clone(),
                },
            ),
            Self::OctaneCaddyfileUnusable { path } => (
                "octaneCaddyfileUnusable",
                "The Caddyfile of Octane at {{path}} has no {$CADDY_GLOBAL_OPTIONS} line or no frankenphp block, so its server cannot be kept on the loopback",
                ErrorArgs::Path { path: path.clone() },
            ),
            Self::NativeOctaneFailed { name, detail } => (
                "nativeOctaneFailed",
                "The Octane server of {{name}} did not start: {{detail}}",
                ErrorArgs::NameDetail {
                    name: name.clone(),
                    detail: detail.clone(),
                },
            ),
            Self::InvalidInput(d) => (
                "invalidInput",
                "Invalid input: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::GarageBucketFailed { command, detail } => (
                "garageBucketFailed",
                "garage bucket {{command}} failed: {{detail}}",
                ErrorArgs::CommandDetail {
                    command: command.clone(),
                    detail: detail.clone(),
                },
            ),
            Self::BucketNameLength { name } => (
                "bucketNameLength",
                "The bucket name {{name}} must be 3 to 63 characters long",
                ErrorArgs::Name { name: name.clone() },
            ),
            Self::BucketNameCharacters { name } => (
                "bucketNameCharacters",
                "The bucket name {{name}} may only hold lowercase letters, digits, periods and hyphens",
                ErrorArgs::Name { name: name.clone() },
            ),
            Self::BucketNameEdges { name } => (
                "bucketNameEdges",
                "The bucket name {{name}} must begin and end with a letter or a digit",
                ErrorArgs::Name { name: name.clone() },
            ),
            Self::BucketNameAdjacentPeriods { name } => (
                "bucketNameAdjacentPeriods",
                "The bucket name {{name}} must not hold two periods in a row",
                ErrorArgs::Name { name: name.clone() },
            ),
            Self::BucketNameIpAddress { name } => (
                "bucketNameIpAddress",
                "The bucket name {{name}} must not be formatted as an IP address",
                ErrorArgs::Name { name: name.clone() },
            ),
            Self::BucketNamePunycode { name } => (
                "bucketNamePunycode",
                "No part of the bucket name {{name}} may begin with xn--",
                ErrorArgs::Name { name: name.clone() },
            ),
            Self::BucketNameReservedPrefix { name } => (
                "bucketNameReservedPrefix",
                "The bucket name {{name}} must not begin with sthree- nor amzn-s3-demo-",
                ErrorArgs::Name { name: name.clone() },
            ),
            Self::BucketNameReservedSuffix { name } => (
                "bucketNameReservedSuffix",
                "The bucket name {{name}} ends with a suffix S3 reserves",
                ErrorArgs::Name { name: name.clone() },
            ),
            Self::VersionNotFound { service, version } => (
                "versionNotFound",
                "{{service}} version {{version}} not found",
                ErrorArgs::ServiceVersion {
                    service: (*service).to_string(),
                    version: version.clone(),
                },
            ),
            Self::AlreadyInstalled(name) => (
                "alreadyInstalled",
                "{{name}} is already installed",
                ErrorArgs::Name { name: name.clone() },
            ),
            Self::MetadataUnavailable(name) => (
                "metadataUnavailable",
                "{{detail}} metadata unavailable",
                ErrorArgs::Detail {
                    detail: name.clone(),
                },
            ),
            Self::NotInstalled(name) => (
                "notInstalled",
                "{{name}} is not installed",
                ErrorArgs::Name { name: name.clone() },
            ),
            Self::Project(e) => e.error_info(),
            Self::Shell(d) => (
                "shell",
                "Shell error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
        }
    }
}

impl ErrorInfo for TeamError {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Infra(e) => e.error_info(),
            Self::NotFound(id) => (
                "teamNotFound",
                "Team not found: {{id}}",
                ErrorArgs::Id { id: id.clone() },
            ),
            Self::MemberAlreadyExists(pk) => (
                "memberAlreadyExists",
                "Member already exists: {{publicKey}}",
                ErrorArgs::PublicKey {
                    public_key: pk.clone(),
                },
            ),
            Self::MemberNotFound(pk) => (
                "memberNotFound",
                "Member not found: {{publicKey}}",
                ErrorArgs::PublicKey {
                    public_key: pk.clone(),
                },
            ),
            Self::NotAdmin(action) => (
                "notAdmin",
                "Admin rights required for: {{action}}",
                ErrorArgs::Action {
                    action: action.clone(),
                },
            ),
            Self::CannotRemoveSelf(d) => (
                "cannotRemoveSelf",
                "Cannot remove yourself: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::LastAdmin(d) => (
                "lastAdmin",
                "Cannot remove or demote the last admin: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::NoTeamSelected => ("noTeamSelected", "No team selected", ErrorArgs::None {}),
            Self::Invitation(d) => (
                "invitationError",
                "Invitation error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Sync(d) => (
                "sync",
                "Sync error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Crypto(d) => (
                "crypto",
                "Crypto error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Crdt(d) => (
                "crdt",
                "CRDT error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::SignatureInvalid(d) => (
                "signatureInvalid",
                "Signature invalid: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::InvalidInput(d) => (
                "invalidInput",
                "Invalid input: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Identity(d) => (
                "identity",
                "Identity error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
        }
    }
}

impl ErrorInfo for IdentityError {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Infra(e) => e.error_info(),
            Self::Identity(d) => (
                "identity",
                "Identity error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Blob(d) => (
                "blob",
                "Blob error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
        }
    }
}

impl ErrorInfo for IntegrationError {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Infra(e) => e.error_info(),
            Self::Validation(d) => (
                "integrationValidation",
                "Integration validation failed: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::CloudProvider(d) => (
                "cloudProviderError",
                "Cloud provider error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::InvalidInput(d) => (
                "invalidInput",
                "Invalid input: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
        }
    }
}

impl ErrorInfo for ServerError {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Infra(e) => e.error_info(),
            Self::Integration(e) => e.error_info(),
            Self::Team(e) => e.error_info(),
            Self::CloudProvider(d) => (
                "cloudProviderError",
                "Cloud provider error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Validation(d) => (
                "serverValidation",
                "Server validation failed: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::InvalidInput(d) => (
                "invalidInput",
                "Invalid input: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
        }
    }
}

impl ErrorInfo for ProjectError {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Infra(e) => e.error_info(),
            Self::NotFound(id) => (
                "projectNotFound",
                "Project not found: {{id}}",
                ErrorArgs::Id { id: id.clone() },
            ),
            Self::AlreadyExists(path) => (
                "projectAlreadyExists",
                "Project already exists at path: {{path}}",
                ErrorArgs::Path { path: path.clone() },
            ),
            Self::HostnameCollision(name) => (
                "hostnameCollision",
                "Hostname collision: too many projects named {{name}}",
                ErrorArgs::Name { name: name.clone() },
            ),
            Self::WatcherError(d) => (
                "watcherError",
                "Directory watcher error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::NoFreePort { start, end } => (
                "noFreePort",
                "No free container port in range {{start}}-{{end}}",
                ErrorArgs::PortRange {
                    start: *start,
                    end: *end,
                },
            ),
            Self::InvalidInput(d) => (
                "invalidInput",
                "Invalid input: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::ServiceChangeInProgress => (
                "serviceChangeInProgress",
                "A database is being updated, reconfigured, stopped or removed; try again when it finishes",
                ErrorArgs::None {},
            ),
            Self::GenerationFailed { step, detail } => (
                "generationFailed",
                "Project generation failed at step '{{step}}': {{detail}}",
                ErrorArgs::StepDetail {
                    step: step.clone(),
                    detail: detail.clone(),
                },
            ),
            Self::CommandFailed {
                command,
                exit_code,
                stderr,
            } => (
                "commandFailed",
                "Command '{{command}}' failed: {{detail}}",
                ErrorArgs::CommandDetail {
                    command: command.clone(),
                    detail: format!("exit {exit_code}: {stderr}"),
                },
            ),
        }
    }
}

impl ErrorInfo for Dns01Error {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Derivation(Dns01Refusal::UnservedHost {
                zone,
                host,
                reason: UnservedReason::NoZoneScopedToken,
            }) => (
                "dns01HostWithoutZoneToken",
                "The zone {{zone}} is hosted by {{host}}, whose API tokens cover a whole project and cannot be limited to one zone",
                ErrorArgs::ZoneHost {
                    zone: zone.clone(),
                    host: host.to_string(),
                },
            ),
            Self::Derivation(Dns01Refusal::UnservedHost {
                zone,
                host,
                reason: UnservedReason::NoModuleInImage,
            }) => (
                "dns01HostWithoutModule",
                "The zone {{zone}} is hosted by {{host}}, for which the production proxy carries no DNS module",
                ErrorArgs::ZoneHost {
                    zone: zone.clone(),
                    host: host.to_string(),
                },
            ),
            Self::Derivation(Dns01Refusal::UnknownHost { zone, nameservers }) => (
                "dns01UnknownHost",
                "The zone {{zone}} is served by unrecognized nameservers: {{nameservers}}",
                ErrorArgs::ZoneNameservers {
                    zone: zone.clone(),
                    nameservers: nameservers.join(", "),
                },
            ),
            Self::Derivation(Dns01Refusal::MixedHosts { zone, nameservers }) => (
                "dns01MixedHosts",
                "The zone {{zone}} is served by nameservers of several hosts: {{nameservers}}",
                ErrorArgs::ZoneNameservers {
                    zone: zone.clone(),
                    nameservers: nameservers.join(", "),
                },
            ),
            Self::Derivation(Dns01Refusal::ResolutionFailed { name, cause }) => (
                "dns01ResolutionFailed",
                "Resolving the nameservers of {{name}} failed: {{detail}}",
                ErrorArgs::NameDetail {
                    name: name.clone(),
                    detail: cause.to_string(),
                },
            ),
            Self::Derivation(Dns01Refusal::ZoneNotFound { hostname }) => (
                "dns01ZoneNotFound",
                "No zone carrying NS records was found for {{name}}",
                ErrorArgs::Name {
                    name: hostname.clone(),
                },
            ),
            Self::TokenMissing { provider, zone } => (
                "dns01TokenMissing",
                "This server holds no {{provider}} DNS-01 token for the zone {{zone}}; deposit one first",
                ErrorArgs::ProviderZone {
                    provider: provider.clone(),
                    zone: zone.clone(),
                },
            ),
            Self::AcmeEmailMissing => (
                "dns01AcmeEmailMissing",
                "DNS-01 needs the ACME email, set it in the settings first",
                ErrorArgs::None {},
            ),
        }
    }
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let (kind, message, args) = match self {
            Self::Infra(e) => e.error_info(),
            Self::Service(e) => e.error_info(),
            Self::Team(e) => e.error_info(),
            Self::Identity(e) => e.error_info(),
            Self::Integration(e) => e.error_info(),
            Self::Project(e) => e.error_info(),
            Self::Server(e) => e.error_info(),
            Self::Dns01(e) => e.error_info(),
        };

        let mut state = serializer.serialize_struct("AppError", 3)?;
        state.serialize_field("kind", kind)?;
        state.serialize_field("message", message)?;
        state.serialize_field("args", &args)?;
        state.end()
    }
}

/// TypeScript-only mirror of [`AppError`]'s serialized shape.
///
/// The proxy is declared inside a private module so it can keep the name
/// `AppError` for specta export without colliding with the Rust enum above.
///
/// `args` is typed as [`super::ErrorArgs`] (the same untagged enum used at
/// runtime) rather than `HashMap<String, serde_json::Value>`, which would
/// trigger an infinite recursion inside `specta-typescript` 0.0.12 when it
/// tries to inline `serde_json::Value`'s self-referential definition.
mod ts_proxy {
    #[derive(specta::Type)]
    #[allow(dead_code)]
    pub struct AppError {
        pub kind: String,
        pub message: String,
        pub args: super::ErrorArgs,
    }
}

impl specta::Type for AppError {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        ts_proxy::AppError::definition(types)
    }
}

pub type Result<T> = std::result::Result<T, AppError>;

#[cfg(test)]
mod tests {
    use crate::domain::dns01::binding::Dns01Error;
    use crate::domain::dns01::derivation::{Dns01Refusal, NsLookupError};
    use crate::domain::dns01::provider::{DnsHost, UnservedReason};

    fn serialized(error: Dns01Error) -> serde_json::Value {
        serde_json::to_value(super::AppError::from(error)).unwrap()
    }

    /// Each DNS-01 refusal is its own kind, so the site form states the rule
    /// the link broke, with the arguments it needs.
    #[test]
    fn every_dns01_refusal_serializes_as_its_own_kind() {
        let zone = || "example.com".to_string();
        let servers = || vec!["a.ns.example".to_string(), "b.ns.example".to_string()];
        let cases = [
            (
                Dns01Error::Derivation(Dns01Refusal::UnservedHost {
                    zone: zone(),
                    host: DnsHost::Hetzner,
                    reason: UnservedReason::NoZoneScopedToken,
                }),
                serde_json::json!({
                    "kind": "dns01HostWithoutZoneToken",
                    "message": "The zone {{zone}} is hosted by {{host}}, whose API tokens cover a whole project and cannot be limited to one zone",
                    "args": {"zone": "example.com", "host": "Hetzner"}
                }),
            ),
            (
                Dns01Error::Derivation(Dns01Refusal::UnservedHost {
                    zone: zone(),
                    host: DnsHost::Bunny,
                    reason: UnservedReason::NoModuleInImage,
                }),
                serde_json::json!({
                    "kind": "dns01HostWithoutModule",
                    "message": "The zone {{zone}} is hosted by {{host}}, for which the production proxy carries no DNS module",
                    "args": {"zone": "example.com", "host": "Bunny"}
                }),
            ),
            (
                Dns01Error::Derivation(Dns01Refusal::UnknownHost {
                    zone: zone(),
                    nameservers: servers(),
                }),
                serde_json::json!({
                    "kind": "dns01UnknownHost",
                    "message": "The zone {{zone}} is served by unrecognized nameservers: {{nameservers}}",
                    "args": {"zone": "example.com", "nameservers": "a.ns.example, b.ns.example"}
                }),
            ),
            (
                Dns01Error::Derivation(Dns01Refusal::MixedHosts {
                    zone: zone(),
                    nameservers: servers(),
                }),
                serde_json::json!({
                    "kind": "dns01MixedHosts",
                    "message": "The zone {{zone}} is served by nameservers of several hosts: {{nameservers}}",
                    "args": {"zone": "example.com", "nameservers": "a.ns.example, b.ns.example"}
                }),
            ),
            (
                Dns01Error::Derivation(Dns01Refusal::ResolutionFailed {
                    name: "app.example.com".into(),
                    cause: NsLookupError::Timeout,
                }),
                serde_json::json!({
                    "kind": "dns01ResolutionFailed",
                    "message": "Resolving the nameservers of {{name}} failed: {{detail}}",
                    "args": {"name": "app.example.com", "detail": "the DNS query timed out"}
                }),
            ),
            (
                Dns01Error::Derivation(Dns01Refusal::ZoneNotFound {
                    hostname: "app.example.com".into(),
                }),
                serde_json::json!({
                    "kind": "dns01ZoneNotFound",
                    "message": "No zone carrying NS records was found for {{name}}",
                    "args": {"name": "app.example.com"}
                }),
            ),
            (
                Dns01Error::TokenMissing {
                    provider: "Cloudflare".into(),
                    zone: zone(),
                },
                serde_json::json!({
                    "kind": "dns01TokenMissing",
                    "message": "This server holds no {{provider}} DNS-01 token for the zone {{zone}}; deposit one first",
                    "args": {"provider": "Cloudflare", "zone": "example.com"}
                }),
            ),
            (
                Dns01Error::AcmeEmailMissing,
                serde_json::json!({
                    "kind": "dns01AcmeEmailMissing",
                    "message": "DNS-01 needs the ACME email, set it in the settings first",
                    "args": {}
                }),
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(serialized(error), expected);
        }
    }

    /// A Linux host without polkit gets a kind of its own, carrying the
    /// gestures to run through sudo instead (issue #434).
    #[test]
    fn a_missing_pkexec_names_the_command_that_does_the_same() {
        let error = super::AppError::from(
            crate::domain::services::error::ServiceError::PkexecNotFound {
                command: "sudo cp 'a.crt' 'b.crt' && sudo update-ca-certificates".into(),
            },
        );
        assert_eq!(
            serde_json::to_value(error).unwrap(),
            serde_json::json!({
                "kind": "pkexecNotFound",
                "message": "pkexec was not found, so Fadogen cannot ask for the rights to trust its local certificate authority; install polkit, or run `{{command}}` yourself in a terminal",
                "args": {"command": "sudo cp 'a.crt' 'b.crt' && sudo update-ca-certificates"}
            })
        );
    }

    /// Each failure of the FrankenPHP installed on demand is a kind of its
    /// own, with the PHP version it was for (issue #485).
    #[test]
    fn every_frankenphp_failure_serializes_as_its_own_kind() {
        use crate::domain::services::error::ServiceError;
        let cases = [
            (
                ServiceError::FrankenphpDownloadFailed {
                    version: "8.5".into(),
                    detail: "HTTP 503".into(),
                },
                serde_json::json!({
                    "kind": "frankenphpDownloadFailed",
                    "message": "The FrankenPHP of PHP {{version}} could not be downloaded: {{detail}}",
                    "args": {"version": "8.5", "detail": "HTTP 503"}
                }),
            ),
            (
                ServiceError::FrankenphpDigestMismatch {
                    version: "8.5".into(),
                },
                serde_json::json!({
                    "kind": "frankenphpDigestMismatch",
                    "message": "The FrankenPHP downloaded for PHP {{version}} does not match the digest of its catalogue, so it was not installed",
                    "args": {"version": "8.5"}
                }),
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(
                serde_json::to_value(super::AppError::from(error)).unwrap(),
                expected
            );
        }
    }

    /// The two refusals of a native Octane start are kinds of their own,
    /// with the file or the project they name (issue #486).
    #[test]
    fn every_native_octane_failure_serializes_as_its_own_kind() {
        use crate::domain::services::error::ServiceError;
        let cases = [
            (
                ServiceError::OctaneCaddyfileUnusable {
                    path: "/p/vendor/laravel/octane/src/Commands/stubs/Caddyfile".into(),
                },
                serde_json::json!({
                    "kind": "octaneCaddyfileUnusable",
                    "message": "The Caddyfile of Octane at {{path}} has no {$CADDY_GLOBAL_OPTIONS} line or no frankenphp block, so its server cannot be kept on the loopback",
                    "args": {"path": "/p/vendor/laravel/octane/src/Commands/stubs/Caddyfile"}
                }),
            ),
            (
                ServiceError::NativeOctaneFailed {
                    name: "shop".into(),
                    detail: "exited with status 1".into(),
                },
                serde_json::json!({
                    "kind": "nativeOctaneFailed",
                    "message": "The Octane server of {{name}} did not start: {{detail}}",
                    "args": {"name": "shop", "detail": "exited with status 1"}
                }),
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(
                serde_json::to_value(super::AppError::from(error)).unwrap(),
                expected
            );
        }
    }

    /// The refusal of a copy over PostgreSQL extensions is a kind of its
    /// own, so the way out it states is translated with the names it gives
    /// (issue #309).
    #[test]
    fn a_copy_refused_over_extensions_names_the_project_and_each_extension() {
        let error = super::AppError::from(
            crate::domain::services::error::ServiceError::UntrustedPostgresExtensions {
                name: "shop".into(),
                extensions: vec!["adminpack".into(), "pg_stat_statements".into()],
            },
        );
        assert_eq!(
            serde_json::to_value(error).unwrap(),
            serde_json::json!({
                "kind": "untrustedPostgresExtensions",
                "message": "The data of {{name}} was not copied: its native database uses extensions only a superuser can create, {{extensions}}. Drop them from the native database, then relaunch the app or switch the project again",
                "args": {"name": "shop", "extensions": "adminpack, pg_stat_statements"}
            })
        );
    }

    /// End-to-end regression for the `serde_json::Value` recursion bug in
    /// `specta-typescript` 0.0.12.
    ///
    /// The built-in `Type` impl for `serde_json::Value` references itself
    /// through `Vec<Value>` and `Map<String, Value>`, so any registered
    /// field that ultimately resolves to `Value` stack-overflows the
    /// bindings exporter at startup. Several of our types used to expose
    /// `Value` directly (`AppError.args`, three `startup_error` fields, and
    /// the `get_datastore_startup_errors` command return type), and the
    /// previous, finer-grained `T::definition` test missed the command
    /// return type because nothing in our code triggered its registration
    /// outside the macro-generated builder.
    ///
    /// Running the full `tauri_specta` export through
    /// [`crate::app::build_specta_builder`] is what `tauri dev` does at
    /// startup, so if the bug ever reappears in any registered type this
    /// test will stack-overflow the same way the real app did.
    #[test]
    fn typescript_export_terminates() {
        let builder = crate::app::build_specta_builder();
        let tmp = tempfile::NamedTempFile::new().expect("create temp file");
        builder
            .export(specta_typescript::Typescript::default(), tmp.path())
            .expect("TypeScript export must succeed");
    }
}
