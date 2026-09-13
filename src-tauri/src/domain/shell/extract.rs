//! Fadogen-shim extraction module.
//!
//! Copies the bundled fadogen-shim binary from resources to bin_dir at first launch.

use crate::domain::services::error::Result;
use crate::infra::{bundled, paths};

/// Ensures fadogen-shim binary is available in bin_dir.
pub async fn ensure_fadogen_shim_extracted(force: bool) -> Result<()> {
    let binary_name = format!("fadogen-shim{}", paths::exe_extension());
    let dest_path = paths::bin_dir()?.join(&binary_name);
    Ok(bundled::extract_bundled_binary(
        "Fadogen-Shim",
        &binary_name,
        &dest_path,
        force,
    )?)
}
