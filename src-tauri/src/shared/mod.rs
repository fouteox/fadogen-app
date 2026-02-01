//! Shared utilities and types used across the application.
//!
//! This module contains cross-cutting concerns:
//! - Type-safe ID wrappers (newtypes)
//! - Event payloads for frontend communication
//! - Common configuration constants

pub mod constants;
pub mod types;

// Re-export for when types are used
#[allow(unused_imports)]
pub use types::*;
