//! Node.js domain models.
//!
//! Note: Bundled and available versions are determined dynamically via
//! `infrastructure::versions::VersionRegistry`. No hardcoded versions here.

use serde::{Deserialize, Serialize};

/// Represents a Node.js version with its status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeVersion {
    pub major: String,
    pub is_default: bool,
    pub is_installed: bool,
    /// Installed patch version (e.g., "22.21.0"), None if not installed.
    pub installed_patch: Option<String>,
    /// Latest available patch version from server.
    pub latest_patch: Option<String>,
    /// True if an update is available (installed_patch < latest_patch).
    pub update_available: bool,
    /// True if this is an LTS (Long Term Support) version.
    pub is_lts: bool,
    /// True if this version has reached end-of-life.
    pub is_eol: bool,
}

/// Node.js version metadata from endoflife.date API.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeMetadata {
    pub major: String,
    pub latest: String,
    #[serde(rename = "isLts")]
    pub is_lts: bool,
    #[serde(rename = "isEol")]
    pub is_eol: bool,
}

/// EndOfLife.date API response structures.
#[derive(Debug, Deserialize)]
pub struct EndOfLifeAPIResponse {
    pub result: EndOfLifeResult,
}

#[derive(Debug, Deserialize)]
pub struct EndOfLifeResult {
    pub releases: Vec<EndOfLifeVersion>,
}

#[derive(Debug, Deserialize)]
pub struct EndOfLifeVersion {
    pub name: String,
    pub latest: LatestVersion,
    #[serde(rename = "isLts")]
    pub is_lts: bool,
    #[serde(rename = "isEol")]
    pub is_eol: bool,
}

#[derive(Debug, Deserialize)]
pub struct LatestVersion {
    pub name: String,
}
