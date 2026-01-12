//! Caddy domain models.

use serde::{Deserialize, Serialize};
use tauri_plugin_shell::process::CommandChild;

/// Caddy process status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CaddyStatus {
    Stopped,
    Running,
}

/// Tracks the running Caddy process.
pub struct RunningCaddy {
    pub child: CommandChild,
    pub pid: u32,
}
