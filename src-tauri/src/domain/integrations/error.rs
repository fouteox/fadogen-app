use thiserror::Error;

#[derive(Debug, Error)]
pub enum IntegrationError {
    #[error(transparent)]
    Infra(#[from] crate::infra::error::InfraError),

    #[error("Integration validation failed: {0}")]
    Validation(String),
    #[error("Cloud provider error: {0}")]
    CloudProvider(String),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
}

impl From<sqlx::Error> for IntegrationError {
    fn from(e: sqlx::Error) -> Self {
        Self::Infra(e.into())
    }
}

/// Explicit conversion from TeamError (no blanket From impl to avoid cross-domain coupling).
pub fn from_team_error(e: crate::domain::teams::error::TeamError) -> IntegrationError {
    match e {
        crate::domain::teams::error::TeamError::Infra(infra) => IntegrationError::Infra(infra),
        other => IntegrationError::CloudProvider(other.to_string()),
    }
}

pub type Result<T> = std::result::Result<T, IntegrationError>;
