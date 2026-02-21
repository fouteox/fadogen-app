use serde::ser::SerializeStruct;
use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("Database migration failed: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Path error: {0}")]
    Path(String),

    #[error("PHP version {0} not found")]
    PhpNotFound(String),

    #[error("PHP-FPM {0} is not running")]
    FpmNotRunning(String),

    #[error("Config generation failed: {0}")]
    ConfigGeneration(String),

    #[error("Caddy is not running")]
    CaddyNotRunning,

    #[error("Port {port} is already in use by {process_info}")]
    PortInUse { port: u16, process_info: String },

    #[error("Project not found: {0}")]
    ProjectNotFound(String),

    #[error("Project already exists at path: {0}")]
    ProjectAlreadyExists(String),

    #[error("Team not found: {0}")]
    TeamNotFound(String),

    #[error("Hostname collision: too many projects named {0}")]
    HostnameCollision(String),

    #[error("Directory watcher error: {0}")]
    WatcherError(String),

    #[error("Download error: {0}")]
    Download(String),

    #[error("Keyring error: {0}")]
    Keyring(String),

    #[error("Identity error: {0}")]
    Identity(String),

    #[error("Blob error: {0}")]
    Blob(String),

    #[error("Crypto error: {0}")]
    Crypto(String),

    #[error("Access denied: {0}")]
    AccessDenied(String),

    #[error("Signature invalid: {0}")]
    SignatureInvalid(String),

    #[error("Version too old: {0}")]
    VersionTooOld(String),

    #[error("Member already exists: {0}")]
    MemberAlreadyExists(String),

    #[error("Member not found: {0}")]
    MemberNotFound(String),

    #[error("Not admin: {0}")]
    NotAdmin(String),

    #[error("Cannot remove self: {0}")]
    CannotRemoveSelf(String),

    #[error("Last admin: {0}")]
    LastAdmin(String),

    #[error("Composer not installed")]
    ComposerNotInstalled,

    #[error("Composer error: {0}")]
    ComposerError(String),

    #[error("Invalid input: {0}")]
    InvalidInput(String),

    #[error("PKI error: {0}")]
    Pki(String),

    #[error("Service not found: {0}")]
    ServiceNotFound(String),

    #[error("Service {0} is already running")]
    ServiceAlreadyRunning(String),

    #[error("Service {0} is not running")]
    ServiceNotRunning(String),

    #[error("Service initialization failed: {0}")]
    ServiceInitFailed(String),

    #[error("Docker is not installed")]
    DockerNotInstalled,

    #[error("Docker daemon is not running")]
    DockerNotRunning,

    #[error("Docker Compose is not available")]
    DockerComposeNotAvailable,

    #[error("Traefik failed to start: {0}")]
    TraefikStartFailed(String),

    #[error("Traefik failed to stop: {0}")]
    TraefikStopFailed(String),

    #[error("Cannot switch mode while services are transitioning")]
    ModeSwitchInProgress,

    #[error("Shell error: {0}")]
    Shell(String),

    #[error("Unsupported shell: {0}")]
    UnsupportedShell(String),

    #[error("Tunnel already active for project {0}")]
    TunnelAlreadyActive(String),

    #[error("Tunnel startup timed out")]
    TunnelTimeout,

    #[error("Tunnel startup failed: {0}")]
    TunnelStartFailed(String),

    #[error("cloudflared binary not found")]
    CloudflaredNotFound,

    #[error("Sync error: {0}")]
    Sync(String),

    #[error("Invitation error: {0}")]
    InvitationError(String),

    #[error("Integration validation failed: {0}")]
    IntegrationValidation(String),

    #[error("Server not found: {0}")]
    ServerNotFound(String),

    #[error("Cloud provider error: {0}")]
    CloudProviderError(String),

    #[error("No team selected")]
    NoTeamSelected,
}

impl AppError {
    /// Expected during startup -- not a true failure.
    pub fn is_already_running(&self) -> bool {
        matches!(self, Self::ServiceAlreadyRunning(_))
    }

    /// Returns (kind, message_template, args) for frontend serialization.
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
            Self::PhpNotFound(v) => (
                "phpNotFound",
                "PHP version {{version}} not found",
                ErrorArgs::Version { version: v.clone() },
            ),
            Self::FpmNotRunning(v) => (
                "fpmNotRunning",
                "PHP-FPM {{version}} is not running",
                ErrorArgs::Version { version: v.clone() },
            ),
            Self::ConfigGeneration(d) => (
                "configGeneration",
                "Config generation failed: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::CaddyNotRunning => (
                "caddyNotRunning",
                "Caddy is not running",
                ErrorArgs::None {},
            ),
            Self::PortInUse { port, process_info } => (
                "portInUse",
                "Port {{port}} is already in use by {{processInfo}}",
                ErrorArgs::PortInUse {
                    port: *port,
                    process_info: process_info.clone(),
                },
            ),
            Self::ProjectNotFound(id) => (
                "projectNotFound",
                "Project not found: {{id}}",
                ErrorArgs::Id { id: id.clone() },
            ),
            Self::ProjectAlreadyExists(path) => (
                "projectAlreadyExists",
                "Project already exists at path: {{path}}",
                ErrorArgs::Path { path: path.clone() },
            ),
            Self::TeamNotFound(id) => (
                "teamNotFound",
                "Team not found: {{id}}",
                ErrorArgs::Id { id: id.clone() },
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
            Self::Crypto(d) => (
                "crypto",
                "Crypto error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::AccessDenied(reason) => (
                "accessDenied",
                "Access denied: {{reason}}",
                ErrorArgs::Reason {
                    reason: reason.clone(),
                },
            ),
            Self::SignatureInvalid(d) => (
                "signatureInvalid",
                "Signature invalid: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::VersionTooOld(d) => (
                "versionTooOld",
                "Version too old: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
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
            Self::ComposerNotInstalled => (
                "composerNotInstalled",
                "Composer is not installed",
                ErrorArgs::None {},
            ),
            Self::ComposerError(d) => (
                "composerError",
                "Composer error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::InvalidInput(d) => (
                "invalidInput",
                "Invalid input: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Pki(d) => (
                "pki",
                "PKI error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::ServiceNotFound(id) => (
                "serviceNotFound",
                "Service not found: {{id}}",
                ErrorArgs::Id { id: id.clone() },
            ),
            Self::ServiceAlreadyRunning(id) => (
                "serviceAlreadyRunning",
                "Service {{id}} is already running",
                ErrorArgs::Id { id: id.clone() },
            ),
            Self::ServiceNotRunning(id) => (
                "serviceNotRunning",
                "Service {{id}} is not running",
                ErrorArgs::Id { id: id.clone() },
            ),
            Self::ServiceInitFailed(d) => (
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
            Self::ModeSwitchInProgress => (
                "modeSwitchInProgress",
                "Cannot switch mode while services are transitioning",
                ErrorArgs::None {},
            ),
            Self::Shell(d) => (
                "shell",
                "Shell error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::UnsupportedShell(shell) => (
                "unsupportedShell",
                "Unsupported shell: {{shell}}",
                ErrorArgs::ShellName {
                    shell: shell.clone(),
                },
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
            Self::Sync(d) => (
                "sync",
                "Sync error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::InvitationError(d) => (
                "invitationError",
                "Invitation error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::IntegrationValidation(d) => (
                "integrationValidation",
                "Integration validation failed: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::ServerNotFound(id) => (
                "serverNotFound",
                "Server not found: {{id}}",
                ErrorArgs::Id { id: id.clone() },
            ),
            Self::CloudProviderError(d) => (
                "cloudProviderError",
                "Cloud provider error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::NoTeamSelected => ("noTeamSelected", "No team selected", ErrorArgs::None {}),
        }
    }
}

/// Structured error args for frontend consumption.
#[derive(Serialize)]
#[serde(untagged)]
enum ErrorArgs {
    PortInUse {
        port: u16,
        #[serde(rename = "processInfo")]
        process_info: String,
    },
    Version {
        version: String,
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
    Reason {
        reason: String,
    },
    PublicKey {
        #[serde(rename = "publicKey")]
        public_key: String,
    },
    Action {
        action: String,
    },
    ShellName {
        shell: String,
    },
    None {},
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let (kind, message, args) = self.error_info();

        let mut state = serializer.serialize_struct("AppError", 3)?;
        state.serialize_field("kind", kind)?;
        state.serialize_field("message", message)?;
        state.serialize_field("args", &args)?;
        state.end()
    }
}

impl From<keyring::Error> for AppError {
    fn from(e: keyring::Error) -> Self {
        AppError::Keyring(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, AppError>;
