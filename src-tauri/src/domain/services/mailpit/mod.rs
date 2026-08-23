//! Mailpit email testing service management.
//!
//! Mailpit is a built-in email testing server that captures all outgoing
//! emails for local development. It starts automatically with the app
//! and cannot be disabled.

mod extract;
pub mod manager;
pub mod model;

pub use extract::ensure_mailpit_extracted;
pub use manager::{SERVICE, start_mailpit_internal};
pub use model::{MAILPIT_SMTP_PORT, MAILPIT_UI_PORT, RunningMailpit};
