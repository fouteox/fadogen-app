//! Settings domain - application configuration management.
//!
//! Handles user preferences and application settings stored in SQLite.

mod commands;
pub mod model;
pub mod repository;

pub use commands::*;
pub use model::DevMode;
