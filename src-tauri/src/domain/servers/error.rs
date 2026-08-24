//! Error type for the servers domain: cloud-provider APIs and VPS provisioning.
//!
//! The servers domain orchestrates provider HTTP APIs, the encrypted team blob,
//! and on-target SSH provisioning, so it composes the lower-level errors of those
//! concerns (`InfraError`, `IntegrationError`, `TeamError`) under its own type
//! instead of borrowing one of them — which let unrelated failures masquerade as
//! integration or infra errors.

use thiserror::Error;

use crate::domain::integrations::error::IntegrationError;
use crate::domain::teams::error::TeamError;
use crate::infra::error::InfraError;

#[derive(Debug, Error)]
pub enum ServerError {
    #[error(transparent)]
    Infra(#[from] InfraError),
    #[error(transparent)]
    Integration(#[from] IntegrationError),
    #[error(transparent)]
    Team(#[from] TeamError),

    #[error("Cloud provider error: {0}")]
    CloudProvider(String),
    #[error("Server validation failed: {0}")]
    Validation(String),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    /// Configuring a DNS provider has no consumer until sites can be deployed
    /// to servers; the command stays declared but refuses with this typed
    /// error so the UI can say why instead of looking broken.
    #[error("Configuring a DNS provider will be available with site deployment")]
    DnsProviderUnavailable,
}

impl From<sqlx::Error> for ServerError {
    fn from(e: sqlx::Error) -> Self {
        Self::Infra(e.into())
    }
}

impl From<std::io::Error> for ServerError {
    fn from(e: std::io::Error) -> Self {
        Self::Infra(e.into())
    }
}

pub type Result<T> = std::result::Result<T, ServerError>;
