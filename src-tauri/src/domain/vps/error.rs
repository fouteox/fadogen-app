//! VPS-specific error types.

use thiserror::Error;

/// Errors that can occur during VPS operations.
#[derive(Debug, Error)]
pub enum VpsError {
    #[error("Invalid or missing VPS credentials")]
    InvalidCredentials,

    #[error("VPS integration is not configured")]
    IntegrationNotConfigured,

    #[error("This integration does not support VPS management")]
    CapabilityNotSupported,

    #[error("{0} VPS management is not yet implemented")]
    NotImplemented(String),

    #[error("Server not found: {0}")]
    ServerNotFound(String),

    #[error("Server creation failed: {0}")]
    CreationFailed(String),

    #[error("Server deletion failed: {0}")]
    DeletionFailed(String),

    #[error("SSH key upload failed: {0}")]
    SshKeyUploadFailed(String),

    #[error("Timeout waiting for server: {0}")]
    Timeout(String),

    #[error("Invalid parameters: {0}")]
    InvalidParameters(String),

    #[error("Rate limited. Please retry after {retry_after:?} seconds")]
    RateLimited { retry_after: Option<u64> },

    #[error("VPS API error: {0}")]
    ApiError(String),

    #[error("Network error: {0}")]
    Network(String),
}

impl serde::Serialize for VpsError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}
