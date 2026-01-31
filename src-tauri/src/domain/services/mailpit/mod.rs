//! Mailpit email testing service management.
//!
//! Mailpit is a built-in email testing server that captures all outgoing
//! emails for local development. It starts automatically with the app
//! and cannot be disabled.

mod commands;
mod manager;
mod model;

pub use commands::*;
pub use manager::{start_mailpit_internal, stop_mailpit_internal};
pub use model::RunningMailpit;
