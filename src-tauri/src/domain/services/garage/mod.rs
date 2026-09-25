//! Garage S3-compatible storage server management.
//!
//! Garage is an optional S3-compatible storage server that can be installed
//! and managed through the app. It's not bundled and must be downloaded separately.
//!
//! In Container mode, Garage is disabled: storage in containers comes with
//! the per-project Units.
//!
//! Note: Garage binaries are only available for macOS and Linux. Windows is not supported.

pub mod bucket_name;
pub mod buckets;
pub mod config;
pub mod credentials;
pub mod download;
pub mod manager;
pub mod model;

pub mod initializer;
pub mod repository;

pub use manager::{SERVICE, start_garage_internal};
