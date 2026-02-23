//! Development mode management.
//!
//! Handles switching between Native mode (Caddy + PHP-FPM + local services)
//! and Docker mode (Traefik container + Spin CLI).

pub mod docker;
pub mod manager;
pub mod model;

pub use docker::check_docker_running;
pub use manager::get_current_mode;
