//! Caddy domain models.

use serde::{Deserialize, Serialize};
use std::process::Child;

/// Caddy process status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CaddyStatus {
    Stopped,
    Running,
}

/// Tracks the running Caddy process.
pub struct RunningCaddy {
    pub child: Child,
    pub pid: u32,
}
