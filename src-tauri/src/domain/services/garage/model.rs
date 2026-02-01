//! Garage domain models.

use serde::{Deserialize, Serialize};
use std::process::Child;

/// Default Garage S3 port.
pub const GARAGE_DEFAULT_S3_PORT: u16 = 3900;

/// Fixed credentials for Garage (same for all installations).
/// These are used for local development only.
pub const GARAGE_ACCESS_KEY_ID: &str = "GK6661646f67656e3067617261";
pub const GARAGE_SECRET_ACCESS_KEY: &str =
    "6661646f67656e67617261676573656372657430303030303030303030303030";

/// Garage process status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum GarageStatus {
    NotInstalled,
    Stopped,
    Running,
}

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

/// Response from get_garage_status command.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GarageStatusResponse {
    pub status: GarageStatus,
    pub startup_error: Option<serde_json::Value>,
    pub config: Option<GarageConfig>,
    pub latest_version: Option<String>,
    pub update_available: bool,
}

/// Metadata from server for Garage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GarageMetadata {
    /// Latest version available.
    pub latest: String,
    /// SHA256 checksum of the archive.
    pub sha256: String,
    /// Filename of the archive.
    pub filename: String,
}

/// Tracks the running Garage process.
pub struct RunningGarage {
    pub child: Child,
    pub pid: u32,
    pub s3_port: u16,
}
