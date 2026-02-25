use thiserror::Error;

#[derive(Debug, Error)]
pub enum ServiceError {
    #[error(transparent)]
    Infra(#[from] crate::infra::error::InfraError),

    #[error("Port {port} is already in use by {process_info}")]
    PortInUse { port: u16, process_info: String },
    #[error("Service not found: {0}")]
    NotFound(String),
    #[error("Service {0} is already running")]
    AlreadyRunning(String),
    #[error("Service {0} is not running")]
    NotRunning(String),
    #[error("Service initialization failed: {0}")]
    InitFailed(String),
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
    #[error("Tunnel already active for project {0}")]
    TunnelAlreadyActive(String),
    #[error("Tunnel startup timed out")]
    TunnelTimeout,
    #[error("Tunnel startup failed: {0}")]
    TunnelStartFailed(String),
    #[error("cloudflared binary not found")]
    CloudflaredNotFound,
    #[error("Config generation failed: {0}")]
    ConfigGeneration(String),
    #[error("PKI error: {0}")]
    Pki(String),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("{service} version {version} not found")]
    VersionNotFound {
        service: &'static str,
        version: String,
    },
    #[error("{0} is already installed")]
    AlreadyInstalled(String),
    #[error("{0} metadata unavailable")]
    MetadataUnavailable(String),
    #[error(transparent)]
    Project(#[from] crate::domain::projects::error::ProjectError),
    #[error("Shell error: {0}")]
    Shell(String),
    #[error("Unsupported shell: {0}")]
    UnsupportedShell(String),
}

impl ServiceError {
    pub fn is_already_running(&self) -> bool {
        matches!(self, Self::AlreadyRunning(_))
    }
}

impl From<sqlx::Error> for ServiceError {
    fn from(e: sqlx::Error) -> Self {
        Self::Infra(e.into())
    }
}

impl From<std::io::Error> for ServiceError {
    fn from(e: std::io::Error) -> Self {
        Self::Infra(e.into())
    }
}

pub type Result<T> = std::result::Result<T, ServiceError>;
