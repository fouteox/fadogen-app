//! Datastore services management (databases and caches).
//!
//! Supports:
//! - Databases: MariaDB, MySQL, PostgreSQL
//! - Caches: Redis, Valkey
//!
//! Features:
//! - Multiple versions per service type (e.g., MariaDB 10 and 11)
//! - Auto-start on app launch
//! - Smart port allocation
//! - Real-time log streaming

pub mod commands;
pub mod download;
mod init;
pub(crate) mod manager;
pub mod model;
mod ports;
pub mod repository;
pub mod service;

// Re-export for internal use
pub use manager::stop_all_services;
pub use model::{RunningService, ServicesMetadata};
pub use repository::get_auto_start_services;
pub use service::DatastoreService;
