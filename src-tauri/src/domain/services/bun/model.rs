//! Bun data models.

use serde::{Deserialize, Serialize};

pub const DISPLAY_NAME: &str = "Bun";
pub const SERVICE_ID: &str = "bun";

/// Bun version info returned to frontend.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct BunInfo {
    pub version: String,
    pub is_installed: bool,
    pub latest_version: Option<String>,
    pub update_available: bool,
}

/// Bun metadata (latest version from GitHub).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BunMetadata {
    pub latest: String,
}

/// GitHub release API response (minimal fields).
#[derive(Debug, Deserialize)]
pub struct GitHubRelease {
    pub tag_name: String,
}
