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

    #[error("Hostname collision: too many projects named {0}")]
    HostnameCollision(String),

    #[error("Directory watcher error: {0}")]
    WatcherError(String),

    #[error("Download error: {0}")]
    Download(String),

    #[error("Keyring error: {0}")]
    Keyring(String),
}

impl serde::Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

pub type Result<T> = std::result::Result<T, AppError>;
