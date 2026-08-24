//! Reverb WebSocket server management.
//!
//! Reverb is an optional Laravel WebSocket server that can be installed
//! and managed through the app. Unlike Mailpit, it's not bundled and
//! must be downloaded separately.
//!
//! In Container mode, Reverb is disabled: WebSockets in containers come with
//! the per-project Units.

pub mod download;
pub mod manager;
pub mod model;

pub mod repository;

pub use manager::{SERVICE, start_reverb_internal};
