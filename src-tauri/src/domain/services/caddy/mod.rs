//! Caddy web server service management.
//!
//! Handles Caddy process lifecycle and Caddyfile generation
//! for local development projects.

#[cfg(test)]
mod admin_socket_tests;
mod caddyfile;
#[cfg(any(target_os = "linux", test))]
#[cfg(unix)]
mod capabilities;
#[cfg(test)]
mod cold_starters;
mod extract;
pub mod manager;
pub mod model;
#[cfg(test)]
mod native_site_tests;
mod orphan;
pub mod pki;

// Re-export public items
pub use caddyfile::{
    hostname_candidate, remove_all_tunnel_caddyfiles, remove_project_caddyfile,
    remove_tunnel_caddyfile, sanitize_hostname, shared_service_host, write_tunnel_caddyfile,
};
pub use extract::ensure_caddy_extracted;
pub use manager::{
    ensure_local_proxy, reconcile_all_projects_internal, reconcile_and_reload_project,
    reconcile_project_internal, regenerate_and_reload, regenerate_main_caddyfile,
    reload_caddy_internal, reload_if_running, start_caddy_internal, stop_caddy_internal,
};
pub use model::{CaddyServiceState, RunningCaddy};
