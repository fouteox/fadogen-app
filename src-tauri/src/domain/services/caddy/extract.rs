//! Caddy extraction module.
//!
//! Platform-specific handling:
//! - Dev (all): Uses pre-extracted binary from src-tauri/binaries/ (setcap applied by setup-binaries.ts on Linux)
//! - Prod Linux: Uses /usr/lib/fadogen/bin/ (moved by postinst with setcap)
//! - Prod macOS/Windows: Copies from bundled resources (no special permissions needed)

use crate::error::{AppError, Result};
use crate::infrastructure::paths;
use log::{debug, info};
use tauri::{AppHandle, Manager};

/// Ensures Caddy binary is available.
/// - Dev mode: Uses pre-extracted binary from src-tauri/binaries/
/// - Prod Linux: Uses /usr/lib/fadogen/bin/ (postinst handles move + setcap)
/// - Prod macOS/Windows: Copies from bundled resources
pub async fn ensure_caddy_extracted(app: &AppHandle) -> Result<()> {
    // caddy_binary_path() already handles dev/prod/platform logic
    // If it returns a path that exists, we're done
    let binary_path = paths::caddy_binary_path()?;
    if binary_path.exists() {
        debug!(
            "[Caddy Extract] Binary already available at {}",
            binary_path.display()
        );
        return Ok(());
    }

    // Only reach here on macOS/Windows prod (Linux uses postinst)
    // Copy from bundled resources
    info!("[Caddy Extract] Copying bundled Caddy binary...");

    let binary_name = paths::caddy_binary_name();
    let resource_dir = app
        .path()
        .resource_dir()
        .map_err(|e| AppError::Path(format!("Could not get resource dir: {}", e)))?;
    let source_path = resource_dir.join(&binary_name);

    if !source_path.exists() {
        return Err(AppError::Path(format!(
            "Bundled Caddy binary not found at {}",
            source_path.display()
        )));
    }

    // Ensure destination directory exists
    let binaries_dir = paths::binaries_dir()?;
    std::fs::create_dir_all(&binaries_dir)?;

    let dest_path = binaries_dir.join(&binary_name);

    // Copy binary
    std::fs::copy(&source_path, &dest_path)?;

    // Set executable permissions on Unix
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&dest_path)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&dest_path, perms)?;
    }

    // Verify copy succeeded
    if !dest_path.exists() {
        return Err(AppError::Path(format!(
            "Copy failed: Caddy binary not created at {}",
            dest_path.display()
        )));
    }

    info!("[Caddy Extract] Caddy binary copied successfully");
    Ok(())
}
