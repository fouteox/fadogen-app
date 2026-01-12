//! Process management trait for local services.
//!
//! This module is scaffolding for future service implementations.

#![allow(dead_code)]

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// Errors that can occur during service operations.
#[derive(Debug, Error)]
pub enum ServiceError {
    #[error("Service {0} is not installed")]
    NotInstalled(String),

    #[error("Service {0} is not running")]
    NotRunning(String),

    #[error("Service {0} is already running")]
    AlreadyRunning(String),

    #[error("Failed to spawn process: {0}")]
    SpawnFailed(String),

    #[error("Failed to stop process: {0}")]
    StopFailed(String),

    #[error("Configuration error: {0}")]
    Configuration(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

impl serde::Serialize for ServiceError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

/// Represents a running managed process.
#[derive(Debug)]
pub struct RunningProcess {
    /// Process ID.
    pub pid: u32,
    /// Service name for display/logging.
    pub name: String,
    /// When the process was started.
    pub started_at: DateTime<Utc>,
}

impl RunningProcess {
    /// Creates a new running process record.
    pub fn new(pid: u32, name: impl Into<String>) -> Self {
        Self {
            pid,
            name: name.into(),
            started_at: Utc::now(),
        }
    }

    /// Returns the uptime duration.
    pub fn uptime(&self) -> chrono::Duration {
        Utc::now() - self.started_at
    }
}

/// Trait for services that manage external processes.
///
/// Each service (PHP-FPM, Caddy, Node.js, etc.) implements this trait
/// to provide a unified interface for lifecycle management.
///
/// # Type Parameters
/// * `Config` - Configuration type needed to start the service
/// * `Status` - Status enum returned by the service
///
/// # Example
///
/// ```ignore
/// struct PhpFpmManager { ... }
///
/// impl ProcessManager for PhpFpmManager {
///     type Config = PhpFpmConfig;
///     type Status = PhpFpmStatus;
///
///     async fn start(&self, config: &Self::Config) -> Result<RunningProcess, ServiceError> {
///         // Start PHP-FPM with the given config
///     }
///
///     async fn stop(&self, process: &mut RunningProcess) -> Result<(), ServiceError> {
///         // Stop the PHP-FPM process gracefully
///     }
///
///     async fn status(&self) -> Self::Status {
///         // Return current status
///     }
/// }
/// ```
#[async_trait]
pub trait ProcessManager: Send + Sync {
    /// Configuration type for starting the service.
    type Config: Send + Sync;
    /// Status type returned by the service.
    type Status: Send + Sync;

    /// Returns the service name for logging.
    fn service_name(&self) -> &'static str;

    /// Starts the service with the given configuration.
    ///
    /// # Arguments
    /// * `config` - Service-specific configuration
    ///
    /// # Returns
    /// Information about the running process.
    async fn start(&self, config: &Self::Config) -> Result<RunningProcess, ServiceError>;

    /// Stops a running service.
    ///
    /// This should perform graceful shutdown where possible
    /// (e.g., SIGTERM before SIGKILL on Unix).
    ///
    /// # Arguments
    /// * `process` - The running process to stop
    async fn stop(&self, process: &mut RunningProcess) -> Result<(), ServiceError>;

    /// Gets the current status of the service.
    async fn status(&self) -> Self::Status;

    /// Returns true if the service is currently running.
    fn is_running(&self) -> bool;
}
