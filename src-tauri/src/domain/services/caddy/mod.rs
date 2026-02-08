//! Caddy web server service management.
//!
//! Handles Caddy process lifecycle and Caddyfile generation
//! for local development projects.

mod caddyfile;
#[cfg(target_os = "linux")]
mod capabilities;
mod commands;
mod extract;
mod manager;
mod model;
pub mod pki;

// Re-export public items
pub use caddyfile::{
    remove_all_tunnel_caddyfiles, remove_project_caddyfile, remove_tunnel_caddyfile,
    sanitize_hostname, write_tunnel_caddyfile,
};
pub use commands::*;
pub use extract::ensure_caddy_extracted;
pub use manager::{
    reconcile_all_projects_internal, reconcile_and_reload_project, regenerate_and_reload,
    regenerate_main_caddyfile, reload_caddy_internal, reload_if_running, start_caddy_internal,
    stop_caddy_internal,
};
pub use model::RunningCaddy;
