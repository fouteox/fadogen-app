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

    #[error("No free container port in range {start}-{end}")]
    NoFreePort { start: u16, end: u16 },

    #[error("Invalid input: {0}")]
    InvalidInput(String),

    #[error("Rust needs the Xcode Command Line Tools")]
    RustMissingXcodeTools,
    #[error("Rust needs a C compiler")]
    RustMissingCc,
    #[error("Rust needs the Visual Studio Build Tools with the C++ workload")]
    RustMissingMsvc,
    #[error("This project requires Rust {minimum} or later")]
    RustOutdated { minimum: String },
    #[error("The Rust selected for this project is older than {minimum}")]
    RustSelectionRequired { minimum: String },

    #[error("A database is being updated, reconfigured, stopped or removed")]
    ServiceChangeInProgress,

    #[error("Project generation failed at step '{step}': {detail}")]
    GenerationFailed { step: String, detail: String },

    #[error("Command failed: {command} (exit {exit_code}): {stderr}")]
    CommandFailed {
        command: String,
        exit_code: i32,
        stderr: String,
    },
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
