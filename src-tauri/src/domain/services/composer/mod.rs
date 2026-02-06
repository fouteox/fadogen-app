//! Composer management.
//!
//! Handles Composer.phar installation, updates, and version tracking.
//! Unlike PHP, Composer is a single-version tool (one .phar file).

mod commands;
pub mod download;
mod extract;
mod model;
pub mod repository;

pub use commands::*;
pub use extract::ensure_bundled_composer_extracted;
pub use model::ComposerMetadata;
