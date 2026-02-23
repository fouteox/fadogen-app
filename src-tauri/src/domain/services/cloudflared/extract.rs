//! Cloudflared extraction module.
//!
//! Copies the bundled cloudflared binary from resources to bin_dir at first launch.

use crate::domain::services::error::Result;
use crate::infra::{bundled, paths};

/// Ensures cloudflared binary is available in bin_dir.
/// Copies from bundled resources if not already present.
pub async fn ensure_cloudflared_extracted() -> Result<()> {
    let binary_name = format!("cloudflared{}", paths::exe_extension());
    let dest_path = paths::cloudflared_binary_path()?;
    Ok(bundled::extract_bundled_binary(
        "Cloudflared",
        &binary_name,
        &dest_path,
    )?)
}
