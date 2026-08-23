//! Mode models.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Serialize;
use tokio::sync::RwLock;

use crate::domain::services::caddy::RunningCaddy;
use crate::domain::services::datastore::RunningService;
use crate::domain::services::mailpit::RunningMailpit;
use crate::domain::services::mode::engine::PodmanStatus;
use crate::domain::services::php::RunningFpm;
use crate::domain::services::singleton::RunningSingleton;
use crate::domain::settings::DevMode;

/// Complete status information for the frontend.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModeStatus {
    /// Current development mode.
    pub current_mode: DevMode,
    /// State of the Engine and whether it makes the Container mode available.
    pub podman: PodmanStatus,
    /// Whether the Traefik container is running.
    pub traefik_running: bool,
    /// Whether Caddy is running (native mode).
    pub caddy_running: bool,
}

/// Runtime handles for stopping all native services during a Docker mode switch.
pub struct NativeStopHandles {
    pub caddy: Arc<RwLock<Option<RunningCaddy>>>,
    pub php_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    pub datastore: Arc<RwLock<HashMap<String, RunningService>>>,
    pub mailpit: Arc<RwLock<Option<RunningMailpit>>>,
    pub reverb: Arc<RwLock<Option<RunningSingleton>>>,
    pub garage: Arc<RwLock<Option<RunningSingleton>>>,
    pub typesense: Arc<RwLock<Option<RunningSingleton>>>,
}
