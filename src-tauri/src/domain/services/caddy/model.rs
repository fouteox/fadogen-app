//! Caddy domain models.

use crate::domain::services::core::process::ManagedProcess;
use serde::{Deserialize, Serialize};
use std::process::Child;

/// Caddy process status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CaddyStatus {
    Stopped,
    Running,
}

/// Response from get_caddy_status command.
/// Includes the status and any startup error that occurred.
/// The startup_error is a serialized error (JSON value) for i18n translation.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CaddyStatusResponse {
    pub status: CaddyStatus,
    // Stored as `Value` so we can keep the serialized form around without
    // re-typing it; exported to TS as `AppError | null` because that's what
    // the runtime actually serializes into this slot.
    #[specta(type = Option<crate::error::AppError>)]
    pub startup_error: Option<serde_json::Value>,
}

/// Tracks the running Caddy process.
/// Runtime handles of the Proxy local (running process, startup error, logs),
/// bundled so callers pass one value instead of the individual Arcs.
pub type CaddyServiceState =
    crate::domain::services::singleton::SingletonServiceState<RunningCaddy, ()>;

pub struct RunningCaddy {
    pub child: Child,
    pub pid: u32,
}

impl ManagedProcess for RunningCaddy {
    fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }
    fn pid(&self) -> u32 {
        self.pid
    }
}
