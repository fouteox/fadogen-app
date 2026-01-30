//! Traefik container management for Docker mode.
//!
//! Manages the Traefik reverse proxy container that handles
//! routing and TLS termination in Docker mode.

mod commands;
mod config;
mod manager;

pub use commands::*;
pub use manager::{start_traefik, stop_traefik};
