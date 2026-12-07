//! PHP domain models.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const DISPLAY_NAME: &str = "PHP";
pub const SERVICE_ID: &str = "php";
use std::process::Child;

use crate::domain::services::core::process::ManagedProcess;

/// Represents a PHP version with its status.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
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
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, specta::Type)]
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

impl ManagedProcess for RunningFpm {
    fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }
    fn pid(&self) -> u32 {
        self.pid
    }
}

/// PHP version metadata from the server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhpVersionMeta {
    pub latest: String,
    pub filename: String,
    pub sha256: String,
    #[serde(rename = "isEol")]
    pub is_eol: bool,
}

/// Whether the PHP metadata of the current platform serves `version` for
/// installation: listed, and not past its end of life. The one reading of
/// the metadata both the install and the plan of a switch back to native
/// make, so the plan never offers what the install refuses.
pub fn serves_install(metadata: &HashMap<String, PhpVersionMeta>, version: &str) -> bool {
    metadata.get(version).is_some_and(|meta| !meta.is_eol)
}

/// Result of removing a PHP version, including default migration info.
pub struct PhpRemoveResult {
    pub updated_projects: Vec<crate::domain::projects::Project>,
    /// The default the removal migrated to, when the removed version WAS
    /// the default: the Container reconciliation of the default-version
    /// pods hangs off it (review of PR #63).
    pub new_default: Option<String>,
    /// `.tool-versions` writes that failed after their rows committed
    /// (review of PR #63).
    pub tool_version_file_failures: Vec<(String, String)>,
}

/// PHP runtime configuration from php.ini.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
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
