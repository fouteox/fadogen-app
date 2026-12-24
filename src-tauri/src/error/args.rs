use serde::Serialize;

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
    Minimum {
        minimum: String,
    },
    ServiceVersionMinimum {
        service: String,
        version: String,
        minimum: String,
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
