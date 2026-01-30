//! Mode status model.

use serde::Serialize;

use crate::domain::settings::DevMode;

/// Complete status information for the frontend.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeStatus {
    /// Current development mode.
    pub current_mode: DevMode,
    /// Whether Docker CLI is installed (docker --version works).
    pub docker_available: bool,
    /// Whether Docker daemon is running (docker info works).
    pub docker_running: bool,
    /// Whether Docker Compose V2 is available (docker compose version works).
    pub compose_available: bool,
    /// Whether the Traefik container is running.
    pub traefik_running: bool,
    /// Whether Caddy is running (native mode).
    pub caddy_running: bool,
}
