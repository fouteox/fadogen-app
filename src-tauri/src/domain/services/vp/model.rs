//! Vite+ domain models.

use serde::{Deserialize, Serialize};

pub const DISPLAY_NAME: &str = "Vite+";

/// A locally installed Node.js version managed by vp.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct VpNodeVersion {
    pub version: String,
    pub current: bool,
    pub default: bool,
}

/// A remote Node.js version available for install via vp.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct VpRemoteVersion {
    pub version: String,
    pub lts: Option<String>,
    pub latest_lts: Option<bool>,
}

/// Response from `vp env list-remote --json`.
#[derive(Debug, Deserialize)]
pub struct VpListRemoteResponse {
    pub versions: Vec<VpRemoteVersion>,
}

/// Status of the vp installation (local-only, no network).
#[derive(Debug, Clone, Serialize, specta::Type)]
pub enum VpStatus {
    /// vp is installed.
    Ready { version: String },
    /// vp is not installed.
    Missing,
}

/// Result of a vp update check (network-bound, resolved off the render path).
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct VpUpdate {
    pub latest_version: Option<String>,
    pub update_available: bool,
}
