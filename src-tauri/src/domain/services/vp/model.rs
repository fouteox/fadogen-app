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

/// Status of the vp installation.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub enum VpStatus {
    /// vp is installed.
    Ready {
        version: String,
        latest_version: Option<String>,
        update_available: bool,
    },
    /// vp is not installed.
    Missing,
}
