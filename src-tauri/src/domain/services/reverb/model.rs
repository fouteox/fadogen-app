//! Reverb domain models.

use crate::domain::services::common::{
    RunningSingleton, ServiceMetadata, ServiceStatusResponse, SingletonConfig,
};
use serde::{Deserialize, Serialize};

/// Default Reverb WebSocket port.
pub const REVERB_DEFAULT_PORT: u16 = 8080;

pub type ReverbStatusResponse = ServiceStatusResponse<ReverbConfig>;
pub type RunningReverb = RunningSingleton;

/// Reverb configuration stored in database.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReverbConfig {
    pub version: String,
    pub port: u16,
    pub auto_start: bool,
    pub installed_at: String,
}

impl SingletonConfig for ReverbConfig {
    fn version(&self) -> &str {
        &self.version
    }
    fn port(&self) -> u16 {
        self.port
    }
    fn auto_start(&self) -> bool {
        self.auto_start
    }
}

/// Wrapper for server response.
#[derive(Debug, Clone, Deserialize)]
pub struct ReverbMetadataResponse {
    pub reverb: ServiceMetadata,
}
