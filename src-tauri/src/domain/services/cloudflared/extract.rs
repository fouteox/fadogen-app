//! Cloudflared extraction module.
//!
//! Keeps the cloudflared binary of bin_dir identical to the bundled one.

use crate::domain::services::error::Result;
use crate::infra::{bundled, paths};

/// Ensures cloudflared binary is available in bin_dir.
pub async fn ensure_cloudflared_extracted() -> Result<()> {
    let binary_name = format!("cloudflared{}", paths::exe_extension());
    let dest_path = paths::cloudflared_binary_path()?;
    Ok(bundled::extract_bundled_binary("Cloudflared", binary_name, dest_path).await?)
}
