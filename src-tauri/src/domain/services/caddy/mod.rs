//! Caddy web server service management.
//!
//! Handles Caddy process lifecycle and Caddyfile generation
//! for local development projects.

mod caddyfile;
mod commands;
mod extract;
mod manager;
mod model;

// Re-export public items
pub use caddyfile::{remove_project_caddyfile, sanitize_hostname};
pub use commands::*;
pub use extract::ensure_caddy_extracted;
pub use manager::{
    reconcile_all_projects_internal, reconcile_and_reload_project, start_caddy_internal,
    stop_caddy_internal,
};
pub use model::RunningCaddy;
