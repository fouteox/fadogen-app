//! Development mode management.
//!
//! Handles switching between Native mode (Caddy + PHP-FPM + local services)
//! and Docker mode (Traefik container + Spin CLI), and detects whether the
//! Engine makes the Container mode available on this machine.

pub mod engine;
pub mod manager;
pub mod model;

pub use engine::Platform;
pub use manager::get_current_mode;
