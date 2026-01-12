//! DNS-specific error types.

use thiserror::Error;

/// Errors that can occur during DNS operations.
#[derive(Debug, Error)]
pub enum DnsError {
    #[error("Invalid or missing DNS credentials")]
    InvalidCredentials,

    #[error("DNS integration is not configured")]
    IntegrationNotConfigured,

    #[error("This integration does not support DNS management")]
    CapabilityNotSupported,

    #[error("{0} DNS management is not yet implemented")]
    NotImplemented(String),

    #[error("DNS zone not found: {0}")]
    ZoneNotFound(String),

    #[error("DNS record not found: {0}")]
    RecordNotFound(String),

    #[error("Record {record_type} '{name}' already exists with different content. Existing: '{existing}', Requested: '{requested}'")]
    RecordAlreadyExists {
        record_type: String,
        name: String,
        existing: String,
        requested: String,
    },

    #[error("Cannot delete protected record type: {0}")]
    ProtectedRecord(String),

    #[error("Rate limited. Please retry after {retry_after:?} seconds")]
    RateLimited { retry_after: Option<u64> },

    #[error("DNS API error: {0}")]
    ApiError(String),

    #[error("Network error: {0}")]
    Network(String),
}

impl serde::Serialize for DnsError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}
