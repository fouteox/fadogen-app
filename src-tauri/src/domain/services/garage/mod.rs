//! Garage S3-compatible storage server management.
//!
//! Garage is an optional S3-compatible storage server that can be installed
//! and managed through the app. It's not bundled and must be downloaded separately.
//!
//! In Docker mode, Garage is disabled as each project manages its own
//! storage instance via docker-compose.
//!
//! Note: Garage binaries are only available for macOS and Linux. Windows is not supported.

pub mod config;
pub mod download;
pub mod manager;
pub mod model;

pub mod initializer;
pub mod repository;

pub use manager::{start_garage_internal, stop_garage_internal};
