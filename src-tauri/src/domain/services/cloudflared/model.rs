//! Cloudflared tunnel models.

use serde::{Deserialize, Serialize};
use std::process::Child;

/// Tunnel lifecycle state, emitted to frontend via events.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TunnelState {
    Idle,
    Starting,
    Running { url: String },
    Stopping,
    Failed { error: String },
}

/// A running cloudflared tunnel process.
pub struct RunningTunnel {
    pub child: Child,
    pub pid: u32,
    pub project_id: String,
    pub public_url: String,
}

/// Response returned to frontend for tunnel status queries.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct TunnelStatusResponse {
    pub state: TunnelState,
}
