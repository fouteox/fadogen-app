use super::{ErrorArgs, ErrorInfo, ServiceError};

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
            Self::DefaultPhpTooOld {
                service,
                version,
                minimum,
            } => (
                "defaultPhpTooOld",
                "{{service}} needs PHP {{minimum}} or later, and the default version is PHP {{version}}",
                ErrorArgs::ServiceVersionMinimum {
                    service: service.clone(),
                    version: version.clone(),
                    minimum: minimum.clone(),
                },
            ),
            Self::ContainerModeUnsupportedPlatform => (
                "containerModeUnsupportedPlatform",
                "Container mode is only available on Linux, on Windows x64 and on macOS with Apple silicon",
                ErrorArgs::None {},
            ),
            Self::UserSystemdUnavailable(d) => (
                "userSystemdUnavailable",
                "The systemd of your session does not answer: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::QuadletGeneratorMissing => (
                "quadletGeneratorMissing",
                "systemd does not find the Quadlet generator of Podman",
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
            #[cfg(any(target_os = "linux", test))]
            Self::PkexecNotFound { command } => (
                "pkexecNotFound",
                "pkexec was not found, so Fadogen cannot ask for the rights to trust its local certificate authority; install polkit, or run `{{command}}` yourself in a terminal",
                ErrorArgs::Command {
                    command: command.clone(),
                },
            ),
            #[cfg(any(target_os = "linux", all(unix, test)))]
            Self::CapabilityToolNotFound => (
                "capabilityToolNotFound",
                "getcap was not found, the port-binding capability of Caddy could not be read",
                ErrorArgs::None {},
            ),
            #[cfg(any(target_os = "linux", all(unix, test)))]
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
