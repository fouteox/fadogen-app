//! Development mode management.
//!
//! Handles switching between Native mode (Caddy + PHP-FPM + local services)
//! and Docker mode (Traefik container + Spin CLI).

mod commands;
mod docker;
mod manager;
mod model;

pub use commands::*;
pub use docker::check_docker_running;
pub use manager::get_current_mode;
