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

    #[error("Caddy is already running")]
    CaddyAlreadyRunning,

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

    #[error("Team already joined: {0}")]
    TeamAlreadyJoined(String),

    #[error("Member already exists: {0}")]
    MemberAlreadyExists(String),

    #[error("Member not found: {0}")]
    MemberNotFound(String),

    #[error("Not admin: {0}")]
    NotAdmin(String),

    #[error("GitHub push failed: {0}")]
    GitHubPushFailed(String),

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
}

impl AppError {
    /// Returns true for errors indicating a service is already running.
    /// These are expected during startup and should not be treated as failures.
    pub fn is_already_running(&self) -> bool {
        matches!(self, Self::CaddyAlreadyRunning | Self::ServiceAlreadyRunning(_))
    }

    /// Returns the i18n message template with {{placeholders}} for frontend translation.
    fn message_template(&self) -> &'static str {
        match self {
            Self::Database(_) => "Database error: {{detail}}",
            Self::Migration(_) => "Database migration failed: {{detail}}",
            Self::Io(_) => "I/O error: {{detail}}",
            Self::Path(_) => "Path error: {{detail}}",
            Self::PhpNotFound(_) => "PHP version {{version}} not found",
            Self::FpmNotRunning(_) => "PHP-FPM {{version}} is not running",
            Self::ConfigGeneration(_) => "Config generation failed: {{detail}}",
            Self::CaddyAlreadyRunning => "Caddy is already running",
            Self::CaddyNotRunning => "Caddy is not running",
            Self::PortInUse { .. } => "Port {{port}} is already in use by {{processInfo}}",
            Self::ProjectNotFound(_) => "Project not found: {{id}}",
            Self::ProjectAlreadyExists(_) => "Project already exists at path: {{path}}",
            Self::TeamNotFound(_) => "Team not found: {{id}}",
            Self::HostnameCollision(_) => "Hostname collision: too many projects named {{name}}",
            Self::WatcherError(_) => "Directory watcher error: {{detail}}",
            Self::Download(_) => "Download error: {{detail}}",
            Self::Keyring(_) => "Keyring error: {{detail}}",
            Self::Identity(_) => "Identity error: {{detail}}",
            Self::Blob(_) => "Blob error: {{detail}}",
            Self::Crypto(_) => "Crypto error: {{detail}}",
            Self::AccessDenied(_) => "Access denied: {{reason}}",
            Self::TeamAlreadyJoined(_) => "Team already joined: {{id}}",
            Self::MemberAlreadyExists(_) => "Member already exists: {{publicKey}}",
            Self::MemberNotFound(_) => "Member not found: {{publicKey}}",
            Self::NotAdmin(_) => "Admin rights required for: {{action}}",
            Self::GitHubPushFailed(_) => "GitHub push failed: {{detail}}",
            Self::ComposerNotInstalled => "Composer is not installed",
            Self::ComposerError(_) => "Composer error: {{detail}}",
            Self::InvalidInput(_) => "Invalid input: {{detail}}",
            Self::Pki(_) => "PKI error: {{detail}}",
            Self::ServiceNotFound(_) => "Service not found: {{id}}",
            Self::ServiceAlreadyRunning(_) => "Service {{id}} is already running",
            Self::ServiceNotRunning(_) => "Service {{id}} is not running",
            Self::ServiceInitFailed(_) => "Service initialization failed: {{detail}}",
            Self::DockerNotInstalled => "Docker is not installed",
            Self::DockerNotRunning => "Docker daemon is not running",
            Self::DockerComposeNotAvailable => "Docker Compose is not available",
            Self::TraefikStartFailed(_) => "Traefik failed to start: {{detail}}",
            Self::TraefikStopFailed(_) => "Traefik failed to stop: {{detail}}",
            Self::ModeSwitchInProgress => "Cannot switch mode while services are transitioning",
            Self::Shell(_) => "Shell error: {{detail}}",
            Self::UnsupportedShell(_) => "Unsupported shell: {{shell}}",
            Self::TunnelAlreadyActive(_) => "Tunnel already active for project {{id}}",
            Self::TunnelTimeout => "Tunnel startup timed out",
            Self::TunnelStartFailed(_) => "Tunnel startup failed: {{detail}}",
            Self::CloudflaredNotFound => "cloudflared binary not found",
        }
    }

    /// Returns the error kind as a camelCase string for frontend.
    fn kind_str(&self) -> &'static str {
        match self {
            Self::Database(_) => "database",
            Self::Migration(_) => "migration",
            Self::Io(_) => "io",
            Self::Path(_) => "path",
            Self::PhpNotFound(_) => "phpNotFound",
            Self::FpmNotRunning(_) => "fpmNotRunning",
            Self::ConfigGeneration(_) => "configGeneration",
            Self::CaddyAlreadyRunning => "caddyAlreadyRunning",
            Self::CaddyNotRunning => "caddyNotRunning",
            Self::PortInUse { .. } => "portInUse",
            Self::ProjectNotFound(_) => "projectNotFound",
            Self::ProjectAlreadyExists(_) => "projectAlreadyExists",
            Self::TeamNotFound(_) => "teamNotFound",
            Self::HostnameCollision(_) => "hostnameCollision",
            Self::WatcherError(_) => "watcherError",
            Self::Download(_) => "download",
            Self::Keyring(_) => "keyring",
            Self::Identity(_) => "identity",
            Self::Blob(_) => "blob",
            Self::Crypto(_) => "crypto",
            Self::AccessDenied(_) => "accessDenied",
            Self::TeamAlreadyJoined(_) => "teamAlreadyJoined",
            Self::MemberAlreadyExists(_) => "memberAlreadyExists",
            Self::MemberNotFound(_) => "memberNotFound",
            Self::NotAdmin(_) => "notAdmin",
            Self::GitHubPushFailed(_) => "gitHubPushFailed",
            Self::ComposerNotInstalled => "composerNotInstalled",
            Self::ComposerError(_) => "composerError",
            Self::InvalidInput(_) => "invalidInput",
            Self::Pki(_) => "pki",
            Self::ServiceNotFound(_) => "serviceNotFound",
            Self::ServiceAlreadyRunning(_) => "serviceAlreadyRunning",
            Self::ServiceNotRunning(_) => "serviceNotRunning",
            Self::ServiceInitFailed(_) => "serviceInitFailed",
            Self::DockerNotInstalled => "dockerNotInstalled",
            Self::DockerNotRunning => "dockerNotRunning",
            Self::DockerComposeNotAvailable => "dockerComposeNotAvailable",
            Self::TraefikStartFailed(_) => "traefikStartFailed",
            Self::TraefikStopFailed(_) => "traefikStopFailed",
            Self::ModeSwitchInProgress => "modeSwitchInProgress",
            Self::Shell(_) => "shell",
            Self::UnsupportedShell(_) => "unsupportedShell",
            Self::TunnelAlreadyActive(_) => "tunnelAlreadyActive",
            Self::TunnelTimeout => "tunnelTimeout",
            Self::TunnelStartFailed(_) => "tunnelStartFailed",
            Self::CloudflaredNotFound => "cloudflaredNotFound",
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
        let args = match self {
            Self::PortInUse { port, process_info } => ErrorArgs::PortInUse {
                port: *port,
                process_info: process_info.clone(),
            },
            Self::PhpNotFound(v) | Self::FpmNotRunning(v) => {
                ErrorArgs::Version { version: v.clone() }
            }
            Self::ProjectNotFound(id)
            | Self::TeamNotFound(id)
            | Self::TeamAlreadyJoined(id) => ErrorArgs::Id { id: id.clone() },
            Self::ProjectAlreadyExists(path) => ErrorArgs::Path { path: path.clone() },
            Self::HostnameCollision(name) => ErrorArgs::Name { name: name.clone() },
            Self::Database(e) => ErrorArgs::Detail {
                detail: e.to_string(),
            },
            Self::Migration(e) => ErrorArgs::Detail {
                detail: e.to_string(),
            },
            Self::Io(e) => ErrorArgs::Detail {
                detail: e.to_string(),
            },
            Self::Path(d)
            | Self::ConfigGeneration(d)
            | Self::WatcherError(d)
            | Self::Download(d)
            | Self::Keyring(d)
            | Self::Identity(d)
            | Self::Blob(d)
            | Self::Crypto(d)
            | Self::GitHubPushFailed(d) => ErrorArgs::Detail { detail: d.clone() },
            Self::AccessDenied(reason) => ErrorArgs::Reason {
                reason: reason.clone(),
            },
            Self::MemberAlreadyExists(pk) | Self::MemberNotFound(pk) => ErrorArgs::PublicKey {
                public_key: pk.clone(),
            },
            Self::NotAdmin(action) => ErrorArgs::Action {
                action: action.clone(),
            },
            Self::CaddyAlreadyRunning
            | Self::CaddyNotRunning
            | Self::ComposerNotInstalled
            | Self::DockerNotInstalled
            | Self::DockerNotRunning
            | Self::DockerComposeNotAvailable
            | Self::ModeSwitchInProgress => ErrorArgs::None {},
            Self::ComposerError(d)
            | Self::InvalidInput(d)
            | Self::Pki(d)
            | Self::ServiceInitFailed(d)
            | Self::TraefikStartFailed(d)
            | Self::TraefikStopFailed(d) => ErrorArgs::Detail { detail: d.clone() },
            Self::ServiceNotFound(id)
            | Self::ServiceAlreadyRunning(id)
            | Self::ServiceNotRunning(id) => ErrorArgs::Id { id: id.clone() },
            Self::Shell(d) => ErrorArgs::Detail { detail: d.clone() },
            Self::UnsupportedShell(shell) => ErrorArgs::ShellName {
                shell: shell.clone(),
            },
            Self::TunnelAlreadyActive(id) => ErrorArgs::Id { id: id.clone() },
            Self::TunnelTimeout | Self::CloudflaredNotFound => ErrorArgs::None {},
            Self::TunnelStartFailed(d) => ErrorArgs::Detail { detail: d.clone() },
        };

        let mut state = serializer.serialize_struct("AppError", 3)?;
        state.serialize_field("kind", self.kind_str())?;
        state.serialize_field("message", self.message_template())?;
        state.serialize_field("args", &args)?;
        state.end()
    }
}

pub type Result<T> = std::result::Result<T, AppError>;
