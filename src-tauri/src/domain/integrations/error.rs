use thiserror::Error;

#[derive(Debug, Error)]
pub enum IntegrationError {
    #[error(transparent)]
    Infra(#[from] crate::infra::error::InfraError),

    #[error("Integration validation failed: {0}")]
    Validation(String),
    #[error("Cloud provider error: {0}")]
    CloudProvider(String),
    #[error("Server not found: {0}")]
    ServerNotFound(String),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
}

impl From<sqlx::Error> for IntegrationError {
    fn from(e: sqlx::Error) -> Self {
        Self::Infra(e.into())
    }
}

impl From<crate::domain::teams::error::TeamError> for IntegrationError {
    fn from(e: crate::domain::teams::error::TeamError) -> Self {
        match e {
            crate::domain::teams::error::TeamError::Infra(infra) => Self::Infra(infra),
            other => Self::CloudProvider(other.to_string()),
        }
    }
}

pub type Result<T> = std::result::Result<T, IntegrationError>;
