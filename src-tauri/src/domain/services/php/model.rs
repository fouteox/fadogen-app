//! PHP domain models.

use serde::{Deserialize, Serialize};
use std::process::Child;

/// PHP version bundled with the app (extracted at first launch).
pub const BUNDLED_VERSION: &str = "8.4";

/// All supported PHP versions.
pub const ALL_VERSIONS: &[&str] = &["8.3", "8.4", "8.5"];

/// Represents a PHP version with its status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhpVersion {
    pub version: String,
    pub short: String,
    pub is_default: bool,
    pub is_installed: bool,
    pub fpm_status: FpmStatus,
    /// Installed patch version (e.g., "8.4.17"), None if not installed or bundled.
    pub installed_patch: Option<String>,
    /// Latest available patch version from server (e.g., "8.4.19").
    pub latest_patch: Option<String>,
    /// True if an update is available (installed_patch < latest_patch).
    pub update_available: bool,
}

/// PHP-FPM process status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum FpmStatus {
    Stopped,
    Running,
    NotInstalled,
}

/// Tracks a running PHP-FPM process.
pub struct RunningFpm {
    pub child: Child,
    pub pid: u32,
}

/// PHP version metadata from the server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhpVersionMeta {
    pub latest: String,
    pub filename: String,
    #[serde(rename = "isEol")]
    pub is_eol: bool,
}

/// Download progress event payload.
#[derive(Debug, Clone, Serialize)]
pub struct DownloadProgress {
    pub version: String,
    pub bytes_downloaded: u64,
    pub total_bytes: u64,
    pub percentage: u8,
}

/// PHP runtime configuration from php.ini.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhpConfig {
    /// Max upload file size in MB.
    pub upload_max_filesize: u32,
    /// Memory limit in MB.
    pub memory_limit: u32,
}

impl Default for PhpConfig {
    fn default() -> Self {
        Self {
            upload_max_filesize: 64,
            memory_limit: 256,
        }
    }
}
