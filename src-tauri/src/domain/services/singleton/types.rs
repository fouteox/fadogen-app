//! Shared types for singleton services.

use super::super::core::process::ManagedProcess;
use crate::domain::services::core::ServiceId;
use crate::domain::services::error::Result;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::process::Child;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Run status for installable singleton services.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ServiceRunStatus {
    NotInstalled,
    Stopped,
    Running,
}

/// A singleton service a project can require during creation.
///
/// Only these singletons are installable as a project prerequisite — unlike the
/// broader `core::ServiceId` (which also covers infrastructure like Caddy and
/// Mailpit), so dispatch over this enum is exhaustive with no "unknown" arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectSingleton {
    Reverb,
    Typesense,
    Garage,
}

impl ProjectSingleton {
    /// Stable string identifier (matches the singleton's `ServiceId` string).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Reverb => "reverb",
            Self::Typesense => "typesense",
            Self::Garage => "garage",
        }
    }

    /// The [`ServiceId`] this singleton is managed under.
    pub const fn service_id(self) -> ServiceId {
        match self {
            Self::Reverb => ServiceId::Reverb,
            Self::Typesense => ServiceId::Typesense,
            Self::Garage => ServiceId::Garage,
        }
    }
}

impl std::fmt::Display for ProjectSingleton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Generic status response for installable singleton services.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatusResponse<C: Serialize> {
    pub status: ServiceRunStatus,
    // Stored as `Value` so we can keep the serialized form around without
    // re-typing it; exported to TS as `AppError | null` because that's what
    // the runtime actually serializes into this slot.
    #[specta(type = Option<crate::error::AppError>)]
    pub startup_error: Option<serde_json::Value>,
    pub config: Option<C>,
    pub latest_version: Option<String>,
    pub update_available: bool,
}

/// Metadata from the update server for a singleton service binary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceMetadata {
    pub latest: String,
    pub sha256: String,
    pub filename: String,
}

/// A running singleton service process (child + pid).
pub struct RunningSingleton {
    pub child: Child,
    pub pid: u32,
}

impl ManagedProcess for RunningSingleton {
    fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }
    fn pid(&self) -> u32 {
        self.pid
    }
}

pub const MAX_LOG_LINES: usize = 100;

/// Groups related state for a singleton service.
pub struct SingletonServiceState<R, M> {
    pub running: Arc<RwLock<Option<R>>>,
    pub startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    pub logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
    pub metadata: Arc<RwLock<Option<M>>>,
}

impl<R, M> SingletonServiceState<R, M> {
    pub fn new() -> Self {
        Self {
            running: Arc::new(RwLock::new(None)),
            startup_error: Arc::new(RwLock::new(None)),
            logs: Arc::new(parking_lot::RwLock::new(VecDeque::with_capacity(
                MAX_LOG_LINES,
            ))),
            metadata: Arc::new(RwLock::new(None)),
        }
    }
}

impl<R, M> Clone for SingletonServiceState<R, M> {
    fn clone(&self) -> Self {
        Self {
            running: self.running.clone(),
            startup_error: self.startup_error.clone(),
            logs: self.logs.clone(),
            metadata: self.metadata.clone(),
        }
    }
}

impl<R, M> Default for SingletonServiceState<R, M> {
    fn default() -> Self {
        Self::new()
    }
}

pub type StandardServiceState = SingletonServiceState<RunningSingleton, ServiceMetadata>;

pub fn get_logs(buffer: &parking_lot::RwLock<VecDeque<String>>) -> Vec<String> {
    buffer.read().iter().cloned().collect()
}

pub fn clear_logs(buffer: &parking_lot::RwLock<VecDeque<String>>) {
    buffer.write().clear();
}

/// Refreshes metadata from the update server.
pub async fn refresh_singleton_metadata(
    metadata_lock: &RwLock<Option<ServiceMetadata>>,
    fetch_metadata: impl std::future::Future<Output = Result<ServiceMetadata>>,
) -> Result<()> {
    let metadata = fetch_metadata.await?;
    *metadata_lock.write().await = Some(metadata);
    Ok(())
}
