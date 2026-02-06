//! Shared types for singleton services (Reverb, Garage, Typesense).

use super::process::ManagedProcess;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::process::Child;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Run status for installable singleton services.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ServiceRunStatus {
    NotInstalled,
    Stopped,
    Running,
}

/// Generic status response for installable singleton services.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatusResponse<C: Serialize> {
    pub status: ServiceRunStatus,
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

/// A running singleton service process (child + pid + port).
pub struct RunningSingleton {
    pub child: Child,
    pub pid: u32,
    pub port: u16,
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
    pub logs: Arc<std::sync::RwLock<VecDeque<String>>>,
    pub metadata: Arc<RwLock<Option<M>>>,
}

impl<R, M> SingletonServiceState<R, M> {
    pub fn new() -> Self {
        Self {
            running: Arc::new(RwLock::new(None)),
            startup_error: Arc::new(RwLock::new(None)),
            logs: Arc::new(std::sync::RwLock::new(VecDeque::with_capacity(MAX_LOG_LINES))),
            metadata: Arc::new(RwLock::new(None)),
        }
    }
}

pub fn get_logs(buffer: &std::sync::RwLock<VecDeque<String>>) -> Vec<String> {
    buffer
        .read()
        .map(|logs| logs.iter().cloned().collect())
        .unwrap_or_default()
}

pub fn clear_logs(buffer: &std::sync::RwLock<VecDeque<String>>) {
    if let Ok(mut logs) = buffer.write() {
        logs.clear();
    }
}
