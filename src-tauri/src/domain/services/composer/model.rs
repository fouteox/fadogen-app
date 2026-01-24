//! Composer data models.

use serde::{Deserialize, Serialize};

/// Composer version info returned to frontend.
#[derive(Debug, Clone, Serialize)]
pub struct ComposerInfo {
    pub version: String,
    pub is_installed: bool,
    pub latest_version: Option<String>,
    pub update_available: bool,
}

/// Composer metadata from the server.
/// From https://binaries.fadogen.app/metadata-composer.json
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposerMetadata {
    pub latest: String,
    pub filename: String,
    pub sha256: String,
}

/// Download progress event payload.
#[derive(Debug, Clone, Serialize)]
pub struct ComposerDownloadProgress {
    pub bytes_downloaded: u64,
    pub total_bytes: u64,
    pub percentage: u8,
}
