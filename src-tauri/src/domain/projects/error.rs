use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProjectError {
    #[error(transparent)]
    Infra(#[from] crate::infra::error::InfraError),

    #[error("Project not found: {0}")]
    NotFound(String),
    #[error("Project already exists at path: {0}")]
    AlreadyExists(String),
    #[error("Hostname collision: too many projects named {0}")]
    HostnameCollision(String),
    #[error("Directory watcher error: {0}")]
    WatcherError(String),
}

impl From<sqlx::Error> for ProjectError {
    fn from(e: sqlx::Error) -> Self {
        Self::Infra(e.into())
    }
}

impl From<std::io::Error> for ProjectError {
    fn from(e: std::io::Error) -> Self {
        Self::Infra(e.into())
    }
}

pub type Result<T> = std::result::Result<T, ProjectError>;
