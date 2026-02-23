//! Cloudflared tunnel management.
//!
//! Provides Quick Tunnel (trycloudflare.com) support for sharing
//! local projects publicly with optional password protection.

mod extract;
pub mod manager;
pub mod model;

pub use extract::ensure_cloudflared_extracted;
pub use manager::stop_all_tunnels_internal;
pub use model::RunningTunnel;
