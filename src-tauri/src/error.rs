use serde::Serialize;
use serde::ser::SerializeStruct;
use thiserror::Error;

use crate::domain::identity::error::IdentityError;
use crate::domain::integrations::error::IntegrationError;
use crate::domain::projects::error::ProjectError;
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
    PublicKey {
        #[serde(rename = "publicKey")]
        public_key: String,
    },
    Action {
        action: String,
    },
    StepDetail {
        step: String,
        detail: String,
    },
    CommandDetail {
        command: String,
        detail: String,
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
            Self::Keyring(d) => (
                "keyring",
                "Keyring error: {{detail}}",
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
            Self::DockerNotInstalled => (
                "dockerNotInstalled",
                "Docker is not installed",
                ErrorArgs::None {},
            ),
            Self::DockerNotRunning => (
                "dockerNotRunning",
                "Docker daemon is not running",
                ErrorArgs::None {},
            ),
            Self::DockerComposeNotAvailable => (
                "dockerComposeNotAvailable",
                "Docker Compose is not available",
                ErrorArgs::None {},
            ),
            Self::TraefikStartFailed(d) => (
                "traefikStartFailed",
                "Traefik failed to start: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::TraefikStopFailed(d) => (
                "traefikStopFailed",
                "Traefik failed to stop: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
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
            Self::InvalidInput(d) => (
                "invalidInput",
                "Invalid input: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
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
    use super::AppError;
    use specta::Type;

    /// Regression: `specta-typescript` 0.0.12 trips into an infinite recursion
    /// when its built-in `Type for serde_json::Value` is reached through a
    /// field, because `Value` is defined to inline `Vec<Value>` and
    /// `Map<String, Value>`, which call back into `Value::definition`.
    ///
    /// Our `AppError` proxy used to embed `HashMap<String, serde_json::Value>`,
    /// and three other status responses exposed `Option<serde_json::Value>`
    /// fields, all of which caused the bindings export to stack-overflow at
    /// startup. This test pins the fix: collecting the definitions of those
    /// types must complete without ever touching `Value`'s self-referential
    /// impl.
    #[test]
    fn types_using_serde_value_do_not_recurse_through_specta() {
        let mut types = specta::Types::default();
        let _ = AppError::definition(&mut types);
        let _ = crate::domain::services::caddy::model::CaddyStatusResponse::definition(&mut types);
        let _ =
            crate::domain::services::mailpit::model::MailpitStatusResponse::definition(&mut types);
        // ServiceStatusResponse is generic; instantiate it with a concrete
        // config type that matches a real usage site.
        let _ =
            crate::domain::services::singleton::ServiceStatusResponse::<()>::definition(&mut types);
    }
}
