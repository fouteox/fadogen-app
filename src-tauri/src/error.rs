use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),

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
}

/// Structured error type for frontend consumption.
/// Serializes to `{ "kind": "errorKind", "args": {...} }` for i18n interpolation.
#[derive(Serialize)]
#[serde(tag = "kind", content = "args")]
#[serde(rename_all = "camelCase")]
enum ErrorKind {
    // Errors with structured arguments for i18n
    PortInUse {
        port: u16,
        #[serde(rename = "processInfo")]
        process_info: String,
    },
    PhpNotFound {
        version: String,
    },
    FpmNotRunning {
        version: String,
    },
    ProjectNotFound {
        id: String,
    },
    ProjectAlreadyExists {
        path: String,
    },
    TeamNotFound {
        id: String,
    },
    HostnameCollision {
        name: String,
    },
    MemberAlreadyExists {
        #[serde(rename = "publicKey")]
        public_key: String,
    },
    MemberNotFound {
        #[serde(rename = "publicKey")]
        public_key: String,
    },
    // Errors with detail message (for technical errors)
    Database {
        detail: String,
    },
    Io {
        detail: String,
    },
    Path {
        detail: String,
    },
    ConfigGeneration {
        detail: String,
    },
    WatcherError {
        detail: String,
    },
    Download {
        detail: String,
    },
    Keyring {
        detail: String,
    },
    Identity {
        detail: String,
    },
    Blob {
        detail: String,
    },
    Crypto {
        detail: String,
    },
    AccessDenied {
        reason: String,
    },
    TeamAlreadyJoined {
        id: String,
    },
    NotAdmin {
        action: String,
    },
    GitHubPushFailed {
        detail: String,
    },
    // Errors without arguments
    CaddyAlreadyRunning,
    CaddyNotRunning,
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let error_kind = match self {
            Self::PortInUse { port, process_info } => ErrorKind::PortInUse {
                port: *port,
                process_info: process_info.clone(),
            },
            Self::PhpNotFound(version) => ErrorKind::PhpNotFound {
                version: version.clone(),
            },
            Self::FpmNotRunning(version) => ErrorKind::FpmNotRunning {
                version: version.clone(),
            },
            Self::ProjectNotFound(id) => ErrorKind::ProjectNotFound { id: id.clone() },
            Self::ProjectAlreadyExists(path) => {
                ErrorKind::ProjectAlreadyExists { path: path.clone() }
            }
            Self::TeamNotFound(id) => ErrorKind::TeamNotFound { id: id.clone() },
            Self::HostnameCollision(name) => ErrorKind::HostnameCollision { name: name.clone() },
            Self::MemberAlreadyExists(public_key) => ErrorKind::MemberAlreadyExists {
                public_key: public_key.clone(),
            },
            Self::MemberNotFound(public_key) => ErrorKind::MemberNotFound {
                public_key: public_key.clone(),
            },
            Self::Database(e) => ErrorKind::Database {
                detail: e.to_string(),
            },
            Self::Io(e) => ErrorKind::Io {
                detail: e.to_string(),
            },
            Self::Path(detail) => ErrorKind::Path {
                detail: detail.clone(),
            },
            Self::ConfigGeneration(detail) => ErrorKind::ConfigGeneration {
                detail: detail.clone(),
            },
            Self::WatcherError(detail) => ErrorKind::WatcherError {
                detail: detail.clone(),
            },
            Self::Download(detail) => ErrorKind::Download {
                detail: detail.clone(),
            },
            Self::Keyring(detail) => ErrorKind::Keyring {
                detail: detail.clone(),
            },
            Self::Identity(detail) => ErrorKind::Identity {
                detail: detail.clone(),
            },
            Self::Blob(detail) => ErrorKind::Blob {
                detail: detail.clone(),
            },
            Self::Crypto(detail) => ErrorKind::Crypto {
                detail: detail.clone(),
            },
            Self::AccessDenied(reason) => ErrorKind::AccessDenied {
                reason: reason.clone(),
            },
            Self::TeamAlreadyJoined(id) => ErrorKind::TeamAlreadyJoined { id: id.clone() },
            Self::NotAdmin(action) => ErrorKind::NotAdmin {
                action: action.clone(),
            },
            Self::GitHubPushFailed(detail) => ErrorKind::GitHubPushFailed {
                detail: detail.clone(),
            },
            Self::CaddyAlreadyRunning => ErrorKind::CaddyAlreadyRunning,
            Self::CaddyNotRunning => ErrorKind::CaddyNotRunning,
        };
        error_kind.serialize(serializer)
    }
}

pub type Result<T> = std::result::Result<T, AppError>;
