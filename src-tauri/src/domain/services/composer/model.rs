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
