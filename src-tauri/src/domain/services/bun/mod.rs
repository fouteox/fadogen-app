//! Bun runtime management.
//!
//! Single-version tool downloaded from GitHub releases.
//! Not bundled with the application.

pub mod download;
pub mod model;
pub mod repository;

pub use model::BunMetadata;
