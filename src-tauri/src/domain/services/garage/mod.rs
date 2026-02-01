//! Garage S3-compatible storage server management.
//!
//! Garage is an optional S3-compatible storage server that can be installed
//! and managed through the app. It's not bundled and must be downloaded separately.
//!
//! In Docker mode, Garage is disabled as each project manages its own
//! storage instance via docker-compose.
//!
//! Note: Garage binaries are only available for macOS and Linux. Windows is not supported.

mod commands;
mod config;
mod download;
mod manager;
mod model;

pub mod initializer;
pub mod repository;

pub use commands::*;
pub use manager::{start_garage_internal, stop_garage_internal};
pub use model::{GarageMetadata, RunningGarage};
