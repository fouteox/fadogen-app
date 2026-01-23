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
/// Serializes to `{ "kind": "errorKind", "message": "..." }`
#[derive(Serialize)]
#[serde(tag = "kind", content = "message")]
#[serde(rename_all = "camelCase")]
enum ErrorKind {
    Database(String),
    Io(String),
    Path(String),
    PhpNotFound(String),
    FpmNotRunning(String),
    ConfigGeneration(String),
    CaddyAlreadyRunning(String),
    CaddyNotRunning(String),
    ProjectNotFound(String),
    ProjectAlreadyExists(String),
    TeamNotFound(String),
    HostnameCollision(String),
    WatcherError(String),
    Download(String),
    Keyring(String),
    Identity(String),
    Blob(String),
    Crypto(String),
    AccessDenied(String),
    TeamAlreadyJoined(String),
    MemberAlreadyExists(String),
    MemberNotFound(String),
    NotAdmin(String),
    GitHubPushFailed(String),
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let message = self.to_string();
        let error_kind = match self {
            Self::Database(_) => ErrorKind::Database(message),
            Self::Io(_) => ErrorKind::Io(message),
            Self::Path(_) => ErrorKind::Path(message),
            Self::PhpNotFound(_) => ErrorKind::PhpNotFound(message),
            Self::FpmNotRunning(_) => ErrorKind::FpmNotRunning(message),
            Self::ConfigGeneration(_) => ErrorKind::ConfigGeneration(message),
            Self::CaddyAlreadyRunning => ErrorKind::CaddyAlreadyRunning(message),
            Self::CaddyNotRunning => ErrorKind::CaddyNotRunning(message),
            Self::ProjectNotFound(_) => ErrorKind::ProjectNotFound(message),
            Self::ProjectAlreadyExists(_) => ErrorKind::ProjectAlreadyExists(message),
            Self::TeamNotFound(_) => ErrorKind::TeamNotFound(message),
            Self::HostnameCollision(_) => ErrorKind::HostnameCollision(message),
            Self::WatcherError(_) => ErrorKind::WatcherError(message),
            Self::Download(_) => ErrorKind::Download(message),
            Self::Keyring(_) => ErrorKind::Keyring(message),
            Self::Identity(_) => ErrorKind::Identity(message),
            Self::Blob(_) => ErrorKind::Blob(message),
            Self::Crypto(_) => ErrorKind::Crypto(message),
            Self::AccessDenied(_) => ErrorKind::AccessDenied(message),
            Self::TeamAlreadyJoined(_) => ErrorKind::TeamAlreadyJoined(message),
            Self::MemberAlreadyExists(_) => ErrorKind::MemberAlreadyExists(message),
            Self::MemberNotFound(_) => ErrorKind::MemberNotFound(message),
            Self::NotAdmin(_) => ErrorKind::NotAdmin(message),
            Self::GitHubPushFailed(_) => ErrorKind::GitHubPushFailed(message),
        };
        error_kind.serialize(serializer)
    }
}

pub type Result<T> = std::result::Result<T, AppError>;
