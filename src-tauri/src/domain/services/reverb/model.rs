//! Reverb domain models.

use serde::{Deserialize, Serialize};
use std::process::Child;

/// Default Reverb WebSocket port.
pub const REVERB_DEFAULT_PORT: u16 = 8080;

/// Reverb process status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ReverbStatus {
    NotInstalled,
    Stopped,
    Running,
}

/// Reverb configuration stored in database.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReverbConfig {
    pub version: String,
    pub port: u16,
    pub auto_start: bool,
    pub installed_at: String,
}

/// Response from get_reverb_status command.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReverbStatusResponse {
    pub status: ReverbStatus,
    pub startup_error: Option<serde_json::Value>,
    pub config: Option<ReverbConfig>,
    pub latest_version: Option<String>,
    pub update_available: bool,
}

/// Wrapper for server response.
#[derive(Debug, Clone, Deserialize)]
pub struct ReverbMetadataResponse {
    pub reverb: ReverbMetadata,
}

/// Metadata from server for Reverb.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReverbMetadata {
    /// Latest version available.
    pub latest: String,
    /// SHA256 checksum of the archive.
    pub sha256: String,
    /// Filename of the archive.
    pub filename: String,
}

/// Tracks the running Reverb process.
pub struct RunningReverb {
    pub child: Child,
    pub pid: u32,
    pub port: u16,
}
