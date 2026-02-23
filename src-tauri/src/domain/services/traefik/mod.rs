//! Traefik container management for Docker mode.
//!
//! Manages the Traefik reverse proxy container that handles
//! routing and TLS termination in Docker mode.

mod config;
pub mod manager;
mod tunnel;

pub use manager::{start_traefik, stop_traefik};
pub use tunnel::{
    remove_all_tunnel_traefik_configs, remove_tunnel_traefik_config, write_tunnel_traefik_config,
};
