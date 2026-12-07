//! Fadogen-shim extraction module.
//!
//! Keeps the fadogen-shim binary of bin_dir identical to the bundled one,
//! the storage the `php` shim of the shell is copied from.

use crate::domain::services::error::Result;
use crate::infra::{bundled, paths};

/// Ensures fadogen-shim binary is available in bin_dir.
pub async fn ensure_fadogen_shim_extracted() -> Result<()> {
    let binary_name = format!("fadogen-shim{}", paths::exe_extension());
    let dest_path = paths::bin_dir()?.join(&binary_name);
    Ok(bundled::extract_bundled_binary("Fadogen-Shim", binary_name, dest_path).await?)
}
