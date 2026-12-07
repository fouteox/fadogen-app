//! Cloudflared extraction module.
//!
//! Installs the bundled cloudflared binary in bin_dir, as `bundled::Refresh`
//! decides.

use crate::domain::services::error::Result;
use crate::infra::{bundled, paths};

/// Ensures cloudflared binary is available in bin_dir.
pub async fn ensure_cloudflared_extracted(refresh: bundled::Refresh) -> Result<()> {
    let binary_name = format!("cloudflared{}", paths::exe_extension());
    let dest_path = paths::cloudflared_binary_path()?;
    Ok(bundled::extract_bundled_binary("Cloudflared", binary_name, dest_path, refresh).await?)
}
