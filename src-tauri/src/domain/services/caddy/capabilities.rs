//! Linux capability management for Caddy.
//!
//! Applies `cap_net_bind_service` so Caddy can bind to ports 80/443 without root.
//! Uses `pkexec` for graphical polkit elevation (same pattern as PKI trust store).

use crate::error::{AppError, Result};
use crate::infrastructure::pkexec;
use log::{debug, info, warn};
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

/// Applies `cap_net_bind_service` via `pkexec setcap` (polkit dialog).
fn apply_net_bind_capability(path: &Path) -> Result<()> {
    let path_str = path
        .to_str()
        .ok_or_else(|| AppError::Path("Non-UTF8 Caddy binary path".into()))?;

    info!("[Caddy] Requesting elevated privileges to set port-binding capability...");

    let status = Command::new("pkexec")
        .args(["setcap", "cap_net_bind_service=+ep", path_str])
        .status()
        .map_err(|e| AppError::ConfigGeneration(format!("Failed to run pkexec setcap: {e}")))?;

    pkexec::check_status(status, "setcap cap_net_bind_service failed")
        .map_err(AppError::ConfigGeneration)?;

    info!("[Caddy] Capability cap_net_bind_service applied successfully");
    Ok(())
}

/// Ensures Caddy has `cap_net_bind_service`. Checks first, applies via polkit if missing.
pub fn ensure_caddy_capabilities(path: &Path) -> Result<()> {
    if has_net_bind_capability(path) {
        debug!("[Caddy] cap_net_bind_service already set");
        return Ok(());
    }

    warn!("[Caddy] cap_net_bind_service missing, requesting elevation...");
    apply_net_bind_capability(path)
}
