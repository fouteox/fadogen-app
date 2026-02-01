//! Reverb WebSocket server management.
//!
//! Reverb is an optional Laravel WebSocket server that can be installed
//! and managed through the app. Unlike Mailpit, it's not bundled and
//! must be downloaded separately.
//!
//! In Docker mode, Reverb is disabled as each project manages its own
//! Reverb instance via docker-compose.

mod commands;
mod download;
mod manager;
mod model;
pub mod repository;

pub use commands::*;
pub use manager::{start_reverb_internal, stop_reverb_internal};
pub use model::{ReverbMetadata, RunningReverb};
pub use repository::should_auto_start as reverb_should_auto_start;
