//! Default version marker file management.
//!
//! Markers are simple text files in `bin_dir()` named `{tool}.default`,
//! such as `php.default`, that contain the version string.
//! `fadogen-shim` reads `php.default` when no `.tool-versions` pins PHP.

use crate::domain::services::error::Result;
use crate::infra::error::InfraError;
use crate::infra::paths;

/// Creates or overwrites a marker file for the default version of a tool.
pub fn set_default(tool: &str, version: &str) -> Result<()> {
    let marker = paths::bin_dir()?.join(format!("{}.default", tool));
    std::fs::write(&marker, version)
        .map_err(|e| InfraError::Path(format!("Failed to write {}: {}", marker.display(), e)))?;
    log::debug!(
        "[VersionMarkers] Created {} default marker: {}",
        tool,
        version
    );
    Ok(())
}

/// Removes the marker file for the default version of a tool.
/// Used when the last installed version is removed.
pub fn remove_marker(tool: &str) -> Result<()> {
    let marker = paths::bin_dir()?.join(format!("{}.default", tool));
    if marker.exists() {
        std::fs::remove_file(&marker).map_err(|e| {
            InfraError::Path(format!("Failed to remove {}: {}", marker.display(), e))
        })?;
        log::debug!("[VersionMarkers] Removed {} default marker", tool);
    }
    Ok(())
}
