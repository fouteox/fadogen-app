//! Typesense domain models.

use serde::{Deserialize, Serialize};
use std::process::Child;

/// Default Typesense port.
pub const TYPESENSE_DEFAULT_PORT: u16 = 8108;

/// Fixed API key for Typesense (same for all installations).
/// Used for local development only.
pub const TYPESENSE_API_KEY: &str = "fadogen-typesense-key";

/// Typesense process status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TypesenseStatus {
    NotInstalled,
    Stopped,
    Running,
}

/// Typesense configuration stored in database.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypesenseConfig {
    pub version: String,
    pub port: u16,
    pub auto_start: bool,
    pub installed_at: String,
}

/// Response from get_typesense_status command.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TypesenseStatusResponse {
    pub status: TypesenseStatus,
    pub startup_error: Option<serde_json::Value>,
    pub config: Option<TypesenseConfig>,
    pub latest_version: Option<String>,
    pub update_available: bool,
}

/// Metadata from server for Typesense.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypesenseMetadata {
    /// Latest version available.
    pub latest: String,
    /// SHA256 checksum of the archive.
    pub sha256: String,
    /// Filename of the archive.
    pub filename: String,
}

/// Tracks the running Typesense process.
pub struct RunningTypesense {
    pub child: Child,
    pub pid: u32,
    pub port: u16,
}
