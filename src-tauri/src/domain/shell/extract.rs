//! Spin-shim extraction module.
//!
//! Copies the bundled spin-shim binary from resources to bin_dir at first launch.

use crate::domain::services::error::Result;
use crate::infra::{bundled, paths};

/// Ensures spin-shim binary is available in bin_dir.
/// Copies from bundled resources if not already present.
pub async fn ensure_spin_shim_extracted() -> Result<()> {
    let binary_name = format!("spin-shim{}", paths::exe_extension());
    let dest_path = paths::bin_dir()?.join(&binary_name);
    Ok(bundled::extract_bundled_binary(
        "Spin-Shim",
        &binary_name,
        &dest_path,
    )?)
}
