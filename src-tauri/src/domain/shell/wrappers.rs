//! Shim installation for PATH integration.
//!
//! Installs the fadogen-shim binary under different names (php, node, etc.)
//! to enable version-aware tool routing on all platforms.
//!
//! Composer uses a special wrapper script instead of a hardlink because
//! Symfony CLI's `isPHPScript()` inspects the file content and rejects
//! native binaries.

use crate::domain::services::error::ServiceError;
use std::path::Path;

type Result<T> = crate::domain::services::error::Result<T>;

/// Tools managed as hardlinks/copies of fadogen-shim.
/// Node.js shims (node, npm, npx) are managed by vp (`vp env setup`).
const SHIM_TOOLS: &[&str] = &["php"];

/// All tools managed by the shim system (shims + composer wrapper).
#[cfg(test)]
const ALL_MANAGED_TOOLS: &[&str] = &["php", "composer"];

#[cfg(windows)]
const EXE_EXT: &str = ".exe";
#[cfg(not(windows))]
const EXE_EXT: &str = "";

/// Installs shims for all managed tools.
/// Copies or hardlinks the fadogen-shim binary under each tool name,
/// and installs the composer wrapper script.
pub fn install_all_shims(bin_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(bin_dir)?;

    let shim_source = bin_dir.join(format!("fadogen-shim{EXE_EXT}"));

    // Skip if shim doesn't exist yet (will be installed on first build)
    if !shim_source.exists() {
        log::debug!(
            "[Shell] Shim not found at {}, skipping installation",
            shim_source.display()
        );
        return Ok(());
    }

    for tool in SHIM_TOOLS {
        install_shim(&shim_source, bin_dir, tool)?;
    }

    install_composer_wrapper(bin_dir)?;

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

/// Installs the composer wrapper script.
///
/// On Unix: a PHP script with `#!/usr/bin/env php` shebang that requires composer.phar.
/// This passes Symfony CLI's `isPHPScript()` check which inspects file content.
///
/// On Windows: a `.cmd` script that invokes php.exe with composer.phar.
/// Symfony CLI recognizes `composer.cmd` and resolves it to the `.phar`.
pub(super) fn install_composer_wrapper(bin_dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        let wrapper_path = bin_dir.join("composer");

        // Remove existing file first to break any hardlink to fadogen-shim,
        // otherwise writing here would overwrite the shared binary.
        if wrapper_path.exists() {
            std::fs::remove_file(&wrapper_path)?;
        }

        let content = "#!/usr/bin/env php\n<?php\nrequire __DIR__ . '/composer.phar';\n";
        std::fs::write(&wrapper_path, content).map_err(|e| {
            ServiceError::Shell(format!(
                "Failed to write composer wrapper {}: {}",
                wrapper_path.display(),
                e
            ))
        })?;

        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&wrapper_path, std::fs::Permissions::from_mode(0o755))?;
        log::debug!(
            "[Shell] Installed composer wrapper: {}",
            wrapper_path.display()
        );
    }

    #[cfg(windows)]
    {
        let wrapper_path = bin_dir.join("composer.cmd");
        let content = "@echo off\r\n\"%~dp0php.exe\" \"%~dp0composer.phar\" %*\r\n";
        std::fs::write(&wrapper_path, content).map_err(|e| {
            ServiceError::Shell(format!(
                "Failed to write composer wrapper {}: {}",
                wrapper_path.display(),
                e
            ))
        })?;
        log::debug!(
            "[Shell] Installed composer wrapper: {}",
            wrapper_path.display()
        );
    }

    Ok(())
}

/// Removes all installed shims.
#[cfg(test)]
fn remove_all_shims(bin_dir: &Path) -> Result<()> {
    for tool in SHIM_TOOLS {
        let target = bin_dir.join(format!("{tool}{EXE_EXT}"));
        if target.exists() {
            std::fs::remove_file(&target)?;
            log::debug!("[Shell] Removed shim: {}", target.display());
        }
    }

    // Remove composer wrapper
    #[cfg(unix)]
    {
        let composer = bin_dir.join("composer");
        if composer.exists() {
            std::fs::remove_file(&composer)?;
        }
    }
    #[cfg(windows)]
    {
        let composer_cmd = bin_dir.join("composer.cmd");
        if composer_cmd.exists() {
            std::fs::remove_file(&composer_cmd)?;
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
    fn test_shim_tools_list() {
        assert!(SHIM_TOOLS.contains(&"php"));
        assert!(!SHIM_TOOLS.contains(&"node"));
        assert!(!SHIM_TOOLS.contains(&"npm"));
        assert!(!SHIM_TOOLS.contains(&"npx"));
        assert!(!SHIM_TOOLS.contains(&"composer"));
    }

    #[test]
    fn test_all_managed_tools_includes_composer() {
        for tool in SHIM_TOOLS {
            assert!(ALL_MANAGED_TOOLS.contains(tool));
        }
        assert!(ALL_MANAGED_TOOLS.contains(&"composer"));
    }

    #[test]
    fn test_install_shims_creates_copies() {
        let temp = TempDir::new().unwrap();
        let bin_dir = temp.path();

        // Create a fake shim source
        let shim_source = bin_dir.join(format!("fadogen-shim{EXE_EXT}"));
        std::fs::write(&shim_source, b"fake shim binary").unwrap();

        // Install shims
        install_all_shims(bin_dir).unwrap();

        // Verify shim tools have hardlinks/copies
        for tool in SHIM_TOOLS {
            let shim_path = bin_dir.join(format!("{tool}{EXE_EXT}"));
            assert!(shim_path.exists(), "Shim not found for {tool}");
        }

        // Verify composer wrapper exists
        #[cfg(unix)]
        {
            let composer = bin_dir.join("composer");
            assert!(composer.exists(), "Composer wrapper not found");
        }
        #[cfg(windows)]
        {
            let composer_cmd = bin_dir.join("composer.cmd");
            assert!(composer_cmd.exists(), "Composer wrapper not found");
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

    #[cfg(unix)]
    #[test]
    fn test_composer_wrapper_content() {
        let temp = TempDir::new().unwrap();
        let bin_dir = temp.path();

        install_composer_wrapper(bin_dir).unwrap();

        let wrapper = bin_dir.join("composer");
        assert!(wrapper.exists());

        let content = std::fs::read_to_string(&wrapper).unwrap();
        assert!(content.starts_with("#!/usr/bin/env php\n"));
        assert!(content.contains("require __DIR__ . '/composer.phar'"));

        // Verify executable permission
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&wrapper).unwrap().permissions().mode();
        assert_eq!(mode & 0o755, 0o755);
    }

    #[test]
    fn test_remove_all_shims() {
        let temp = TempDir::new().unwrap();
        let bin_dir = temp.path();

        // Create fake shims
        for tool in SHIM_TOOLS {
            let path = bin_dir.join(format!("{tool}{EXE_EXT}"));
            std::fs::write(&path, b"fake").unwrap();
        }
        // Create composer wrapper
        #[cfg(unix)]
        std::fs::write(bin_dir.join("composer"), b"wrapper").unwrap();
        #[cfg(windows)]
        std::fs::write(bin_dir.join("composer.cmd"), b"wrapper").unwrap();

        // Remove them
        remove_all_shims(bin_dir).unwrap();

        // Verify all removed
        for tool in SHIM_TOOLS {
            let path = bin_dir.join(format!("{tool}{EXE_EXT}"));
            assert!(!path.exists(), "Shim still exists for {tool}");
        }
        #[cfg(unix)]
        assert!(!bin_dir.join("composer").exists());
        #[cfg(windows)]
        assert!(!bin_dir.join("composer.cmd").exists());
    }
}
