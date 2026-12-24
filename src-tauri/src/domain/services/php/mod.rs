//! PHP-FPM service management.
//!
//! Handles PHP-FPM/CGI process lifecycle, configuration generation,
//! and version management.
//!
//! Platform differences:
//! - macOS/Linux: PHP-FPM with Unix sockets or TCP
//! - Windows: PHP-CGI with TCP binding

pub mod cacert;
pub mod config;
pub mod download;
mod fpm_master;
pub mod frankenphp;
pub mod manager;
pub mod model;
pub mod native_octane;
#[cfg(test)]
mod native_serving_tests;
pub mod repository;
pub mod service;
mod serving_env;

// Re-export public items
pub use download::BundledPhp;
pub use manager::{start_fpm_internal, stop_all_fpm_internal};
pub use model::RunningFpm;
pub use service::PhpService;
