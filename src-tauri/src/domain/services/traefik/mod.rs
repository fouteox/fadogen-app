//! Traefik container management for Docker mode.
//!
//! Manages the Traefik reverse proxy container that handles
//! routing and TLS termination in Docker mode.

mod commands;
mod config;
mod manager;
mod tunnel;

pub use commands::*;
pub use manager::{start_traefik, stop_traefik};
pub use tunnel::{
    remove_all_tunnel_traefik_configs, remove_tunnel_traefik_config,
    write_tunnel_traefik_config,
};
