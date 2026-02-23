//! Default version marker file management.
//!
//! Markers are simple text files in `bin_dir()` named `{tool}.default`
//! (e.g., `php.default`, `node.default`) that contain the version string.
//! These are used by shell integration to determine the active version.

use crate::domain::services::error::Result;
use crate::infra::error::InfraError;
use crate::infra::paths;

/// Creates a marker file for the default version of a tool.
fn create_marker(tool: &str, version: &str) -> Result<()> {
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

/// Creates a marker file for the default PHP version (e.g., "8.4").
pub fn set_php_default(version: &str) -> Result<()> {
    create_marker("php", version)
}

/// Creates a marker file for the default Node.js version (e.g., "24").
pub fn set_node_default(major: &str) -> Result<()> {
    create_marker("node", major)
}
