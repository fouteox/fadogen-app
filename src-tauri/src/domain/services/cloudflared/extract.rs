//! Cloudflared extraction module.
//!
//! Copies the bundled cloudflared binary from resources to bin_dir at first launch.

use log::{debug, info};

use crate::error::{AppError, Result};
use crate::infrastructure::paths;

/// Ensures cloudflared binary is available in bin_dir.
/// Copies from bundled resources if not already present.
pub async fn ensure_cloudflared_extracted() -> Result<()> {
    let binary_path = paths::cloudflared_binary_path()?;
    if binary_path.exists() {
        debug!(
            "[Cloudflared Extract] Binary already available at {}",
            binary_path.display()
        );
        return Ok(());
    }

    info!("[Cloudflared Extract] Copying bundled cloudflared binary...");

    let binary_name = format!("cloudflared{}", paths::exe_extension());
    let source_path = paths::resolve_resource(&format!("resources/{}", binary_name))?;

    let bin_dir = paths::bin_dir()?;
    std::fs::create_dir_all(&bin_dir)?;

    let dest_path = bin_dir.join(&binary_name);
    std::fs::copy(&source_path, &dest_path)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&dest_path)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&dest_path, perms)?;
    }

    if !dest_path.exists() {
        return Err(AppError::Path(format!(
            "Copy failed: cloudflared binary not created at {}",
            dest_path.display()
        )));
    }

    info!("[Cloudflared Extract] Cloudflared binary copied successfully");
    Ok(())
}
