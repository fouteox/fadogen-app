//! Typesense search server management.
//!
//! Typesense is an optional search server that can be installed
//! and managed through the app. It's not bundled and must be downloaded separately.
//!
//! In Container mode, Typesense is disabled: search in containers comes with
//! the per-project Units.
//!
//! Note: Typesense binaries are only available for macOS and Linux. Windows is not supported.

pub mod credentials;
pub mod download;
pub mod manager;
pub mod model;

pub mod repository;

pub use manager::{SERVICE, start_typesense_internal};
