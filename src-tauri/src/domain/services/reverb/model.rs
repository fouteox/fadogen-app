//! Reverb domain models.

use crate::domain::services::singleton::{
    ServiceMetadata, ServiceStatusResponse, StandardSingletonConfig,
};

/// Default Reverb WebSocket port.
pub const REVERB_DEFAULT_PORT: u16 = 8080;

pub type ReverbConfig = StandardSingletonConfig;
pub type ReverbStatusResponse = ServiceStatusResponse<ReverbConfig>;

/// Wrapper for server response.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ReverbMetadataResponse {
    pub reverb: ServiceMetadata,
}
