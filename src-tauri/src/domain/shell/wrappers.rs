//! Shim installation for PATH integration.
//!
//! Installs the spin-shim binary under different names (php, node, etc.)
//! to enable version-aware tool routing on all platforms.

use crate::domain::services::error::ServiceError;
use std::path::Path;

type Result<T> = crate::domain::services::error::Result<T>;

/// Tools managed by the shim system.
const MANAGED_TOOLS: &[&str] = &["php", "node", "npm", "npx", "composer"];

#[cfg(windows)]
const EXE_EXT: &str = ".exe";
#[cfg(not(windows))]
const EXE_EXT: &str = "";

/// Installs shims for all managed tools.
/// Copies or hardlinks the spin-shim binary under each tool name.
pub fn install_all_shims(bin_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(bin_dir)?;

    let shim_source = bin_dir.join(format!("spin-shim{EXE_EXT}"));

    // Skip if shim doesn't exist yet (will be installed on first build)
    if !shim_source.exists() {
        log::debug!(
            "[Shell] Shim not found at {}, skipping installation",
            shim_source.display()
        );
        return Ok(());
    }

    for tool in MANAGED_TOOLS {
        install_shim(&shim_source, bin_dir, tool)?;
    }

    log::info!("[Shell] Installed shims to {}", bin_dir.display());
    Ok(())
}

/// Installs a shim for a specific tool by copying or hardlinking.
fn install_shim(shim_source: &Path, bin_dir: &Path, tool: &str) -> Result<()> {
    let target = bin_dir.join(format!("{tool}{EXE_EXT}"));

    // Skip if target is the source
    if target == shim_source {
        return Ok(());
    }

    // Remove existing file if present
    if target.exists() {
        std::fs::remove_file(&target).map_err(|e| {
            ServiceError::Shell(format!(
                "Failed to remove existing shim {}: {}",
                target.display(),
                e
            ))
        })?;
    }

    // Try hardlink first (saves disk space), fallback to copy
    if std::fs::hard_link(shim_source, &target).is_err() {
        std::fs::copy(shim_source, &target).map_err(|e| {
            ServiceError::Shell(format!(
                "Failed to copy shim {} -> {}: {}",
                shim_source.display(),
                target.display(),
                e
            ))
        })?;
    }

    // Set executable permission on Unix
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))?;
    }

    log::debug!("[Shell] Installed shim: {}", target.display());
    Ok(())
}

/// Removes all installed shims.
#[cfg(test)]
fn remove_all_shims(bin_dir: &Path) -> Result<()> {
    for tool in MANAGED_TOOLS {
        let target = bin_dir.join(format!("{tool}{EXE_EXT}"));
        if target.exists() {
            std::fs::remove_file(&target)?;
            log::debug!("[Shell] Removed shim: {}", target.display());
        }
    }

    log::info!("[Shell] Removed all shims from {}", bin_dir.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_managed_tools_list() {
        assert!(MANAGED_TOOLS.contains(&"php"));
        assert!(MANAGED_TOOLS.contains(&"node"));
        assert!(MANAGED_TOOLS.contains(&"npm"));
        assert!(MANAGED_TOOLS.contains(&"npx"));
        assert!(MANAGED_TOOLS.contains(&"composer"));
    }

    #[test]
    fn test_install_shims_creates_copies() {
        let temp = TempDir::new().unwrap();
        let bin_dir = temp.path();

        // Create a fake shim source
        let shim_source = bin_dir.join(format!("spin-shim{EXE_EXT}"));
        std::fs::write(&shim_source, b"fake shim binary").unwrap();

        // Install shims
        install_all_shims(bin_dir).unwrap();

        // Verify all tools have shims
        for tool in MANAGED_TOOLS {
            let shim_path = bin_dir.join(format!("{tool}{EXE_EXT}"));
            assert!(shim_path.exists(), "Shim not found for {tool}");
        }
    }

    #[test]
    fn test_install_shims_skips_missing_source() {
        let temp = TempDir::new().unwrap();
        let bin_dir = temp.path();

        // Don't create shim source - should succeed without error
        let result = install_all_shims(bin_dir);
        assert!(result.is_ok());
    }

    #[test]
    fn test_remove_all_shims() {
        let temp = TempDir::new().unwrap();
        let bin_dir = temp.path();

        // Create fake shims
        for tool in MANAGED_TOOLS {
            let path = bin_dir.join(format!("{tool}{EXE_EXT}"));
            std::fs::write(&path, b"fake").unwrap();
        }

        // Remove them
        remove_all_shims(bin_dir).unwrap();

        // Verify all removed
        for tool in MANAGED_TOOLS {
            let path = bin_dir.join(format!("{tool}{EXE_EXT}"));
            assert!(!path.exists(), "Shim still exists for {tool}");
        }
    }
}
