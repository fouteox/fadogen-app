//! Linux capability management for Caddy.
//!
//! Checks `cap_net_bind_service` so Caddy can bind to ports 80/443 without root.
//! The capability is applied via the PKI trust store setup (single pkexec call).

use std::path::Path;
use std::process::Command;

/// Checks if the Caddy binary already has `cap_net_bind_service`.
pub fn has_net_bind_capability(path: &Path) -> bool {
    Command::new("getcap")
        .arg(path)
        .output()
        .map(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout).contains("cap_net_bind_service")
        })
        .unwrap_or(false)
}
