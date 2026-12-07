//! Fadogen-shim extraction module.
//!
//! Installs the bundled fadogen-shim binary in bin_dir, as `bundled::Refresh`
//! decides: the storage the `php` shim of the shell is copied from.

use crate::domain::services::error::Result;
use crate::infra::{bundled, paths};

/// Ensures fadogen-shim binary is available in bin_dir.
pub async fn ensure_fadogen_shim_extracted(refresh: bundled::Refresh) -> Result<()> {
    let binary_name = format!("fadogen-shim{}", paths::exe_extension());
    let dest_path = paths::bin_dir()?.join(&binary_name);
    Ok(bundled::extract_bundled_binary("Fadogen-Shim", binary_name, dest_path, refresh).await?)
}
