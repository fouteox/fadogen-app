//! Garage domain models.

use crate::domain::services::common::{RunningSingleton, ServiceStatusResponse, SingletonConfig};
use serde::{Deserialize, Serialize};

/// Default Garage S3 port.
pub const GARAGE_DEFAULT_S3_PORT: u16 = 3900;

/// Fixed credentials for Garage (same for all installations).
/// These are used for local development only.
pub const GARAGE_ACCESS_KEY_ID: &str = "GK6661646f67656e3067617261";
pub const GARAGE_SECRET_ACCESS_KEY: &str =
    "6661646f67656e67617261676573656372657430303030303030303030303030";

pub type GarageStatusResponse = ServiceStatusResponse<GarageConfig>;
pub type RunningGarage = RunningSingleton;

/// Garage configuration stored in database.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GarageConfig {
    pub version: String,
    pub s3_port: u16,
    pub auto_start: bool,
    pub is_initialized: bool,
    pub rpc_secret: String,
    pub installed_at: String,
}

impl SingletonConfig for GarageConfig {
    fn version(&self) -> &str {
        &self.version
    }
    fn port(&self) -> u16 {
        self.s3_port
    }
    fn auto_start(&self) -> bool {
        self.auto_start
    }
}
