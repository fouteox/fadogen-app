//! Composer data models.

use serde::{Deserialize, Serialize};

pub const DISPLAY_NAME: &str = "Composer";
pub const SERVICE_ID: &str = "composer";

/// Composer metadata from the server.
/// From the binaries server metadata endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposerMetadata {
    pub latest: String,
    pub filename: String,
    pub sha256: String,
}
