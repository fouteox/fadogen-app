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

pub mod download;
mod init;
pub mod manager;
pub mod model;
pub mod ports;
#[cfg(all(test, windows))]
mod published_datastore_tests;
pub mod repository;
pub mod service;
mod shutdown;

// Re-export for internal use
pub use manager::stop_all_services;
pub use model::RunningService;
pub use repository::get_auto_start_services;
pub use service::DatastoreService;
