//! PHP-FPM service management.
//!
//! Handles PHP-FPM/CGI process lifecycle, configuration generation,
//! and version management.
//!
//! Platform differences:
//! - macOS/Linux: PHP-FPM with Unix sockets or TCP
//! - Windows: PHP-CGI with TCP binding

pub mod cacert;
mod commands;
mod config;
pub mod download;
mod manager;
mod model;
pub mod repository;
pub mod service;

// Re-export public items
pub use commands::*;
pub use download::ensure_bundled_php_extracted;
pub use manager::{start_fpm_internal, stop_all_fpm_internal};
pub use model::{PhpVersionMeta, RunningFpm};
pub use service::PhpService;
