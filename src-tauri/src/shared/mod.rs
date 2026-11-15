//! Shared utilities and types used across the application.
//!
//! This module contains cross-cutting concerns:
//! - Common configuration constants

pub mod constants;
pub mod event_emitter;
pub mod events;
pub mod shell;
#[cfg(all(test, unix))]
pub(crate) mod test_exec;
