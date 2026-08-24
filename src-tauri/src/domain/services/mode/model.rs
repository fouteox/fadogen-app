//! Mode models.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Serialize;
use tokio::sync::RwLock;

use crate::domain::services::cloudflared::RunningTunnel;
use crate::domain::services::datastore::RunningService;
use crate::domain::services::error::Result;
use crate::domain::services::mailpit::RunningMailpit;
use crate::domain::services::mode::engine::PodmanStatus;
use crate::domain::services::mode::machine::MachineState;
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
    /// State of the default Machine, `None` when it could not be observed
    /// (Engine unavailable, or the list itself failed).
    pub machine: Option<MachineState>,
    /// Whether the Proxy local is running.
    pub caddy_running: bool,
}

/// Runtime handles of every native service the Container mode stops. The
/// Proxy local is deliberately absent: it keeps running in both modes.
pub struct NativeStopHandles {
    pub php_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    pub datastore: Arc<RwLock<HashMap<String, RunningService>>>,
    pub mailpit: Arc<RwLock<Option<RunningMailpit>>>,
    pub reverb: Arc<RwLock<Option<RunningSingleton>>>,
    pub garage: Arc<RwLock<Option<RunningSingleton>>>,
    pub typesense: Arc<RwLock<Option<RunningSingleton>>>,
    /// Local tunnels route through project Caddyfiles the Container mode no
    /// longer imports, so they are torn down with the natives.
    pub tunnels: Arc<RwLock<HashMap<String, RunningTunnel>>>,
}

/// The side effects a mode switch drives on the local stack, behind a seam so
/// the switch sequence can be tested against the scripted Podman without
/// real processes. The application layer implements it on its state.
pub trait ModeSwitchSteps {
    /// Stops every native service except the Proxy local and waits for the
    /// Mailpit ports to be released.
    async fn stop_native_services(&mut self);

    /// Regenerates the main Caddyfile for `mode` and applies it to the Proxy
    /// local: reloaded when running, started otherwise.
    async fn apply_local_proxy(&mut self, mode: DevMode) -> Result<()>;

    /// Starts the native services back (the Proxy local included when it is
    /// not running).
    async fn start_native_services(&mut self);
}
