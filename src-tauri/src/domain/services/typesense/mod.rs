//! Typesense search server management.
//!
//! Typesense is an optional search server that can be installed
//! and managed through the app. It's not bundled and must be downloaded separately.
//!
//! In Docker mode, Typesense is disabled as each project manages its own
//! search instance via docker-compose.
//!
//! Note: Typesense binaries are only available for macOS and Linux. Windows is not supported.

mod commands;
mod download;
mod manager;
mod model;

pub mod repository;

pub use commands::*;
pub use manager::{start_typesense_internal, stop_typesense_internal};
pub use model::{RunningTypesense, TypesenseMetadata};
