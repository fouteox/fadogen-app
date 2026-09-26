//! Shim installation for PATH integration.
//!
//! Installs a copy of the fadogen-shim binary as `php` to enable
//! version-aware PHP routing on all platforms.
//!
//! Composer uses a special wrapper script instead of a shim because
//! Symfony CLI's `isPHPScript()` inspects the file content and rejects
//! native binaries.

use super::files::{Mode, install_file};
use crate::domain::services::error::ServiceError;
use std::path::Path;

type Result<T> = crate::domain::services::error::Result<T>;

#[cfg(windows)]
const EXE_EXT: &str = ".exe";
#[cfg(not(windows))]
const EXE_EXT: &str = "";

/// A PHP script with a `#!/usr/bin/env php` shebang that requires
/// composer.phar, which passes Symfony CLI's `isPHPScript()` content check.
#[cfg(unix)]
const COMPOSER_WRAPPER: (&str, &str, Mode) = (
    "composer",
    "#!/usr/bin/env php\n<?php\nrequire __DIR__ . '/composer.phar';\n",
    Mode::Executable,
);

/// A batch script that runs composer.phar with the `php.exe` shim, as the
/// `composer.bat` of Composer's Windows installer does; Symfony CLI
/// recognizes `composer.cmd` and resolves it to the `.phar`. Delayed
/// expansion stays off so a `!` in a path or argument is passed as is.
/// Windows runs it by its extension, so it has no executable mode.
#[cfg(windows)]
const COMPOSER_WRAPPER: (&str, &str, Mode) = (
    "composer.cmd",
    "@echo off\r\nsetlocal DisableDelayedExpansion\r\n\"%~dp0php.exe\" \"%~dp0composer.phar\" %*\r\n",
    Mode::Regular,
);

/// Installs the `php` shim and the composer wrapper.
pub fn install_all_shims(bin_dir: &Path) -> Result<()> {
    let shim_source = bin_dir.join(format!("fadogen-shim{EXE_EXT}"));

    // Skip if shim doesn't exist yet (will be installed on first build)
    if !shim_source.exists() {
        log::debug!(
            "[Shell] Shim not found at {}, skipping installation",
            shim_source.display()
        );
        return Ok(());
    }

    let shim = std::fs::read(&shim_source)?;
    let target = bin_dir.join(format!("php{EXE_EXT}"));
    if install_file(&target, &shim, Mode::Executable).map_err(|e| {
        ServiceError::Shell(format!("Failed to install shim {}: {e}", target.display()))
    })? {
        log::debug!("[Shell] Installed shim: {}", target.display());
    }

    install_composer_wrapper(bin_dir)
}

/// Installs the composer wrapper script. The composer download extracts the
/// raw PHAR under the wrapper's name, so it is restored afterwards.
pub(super) fn install_composer_wrapper(bin_dir: &Path) -> Result<()> {
    let (name, content, mode) = COMPOSER_WRAPPER;
    let target = bin_dir.join(name);
    if install_file(&target, content.as_bytes(), mode).map_err(|e| {
        ServiceError::Shell(format!(
            "Failed to write composer wrapper {}: {e}",
            target.display()
        ))
    })? {
        log::debug!("[Shell] Installed composer wrapper: {}", target.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn install_with_fake_shim() -> TempDir {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join(format!("fadogen-shim{EXE_EXT}"));
        std::fs::write(&source, b"fake shim binary").unwrap();
        install_all_shims(temp.path()).unwrap();
        temp
    }

    #[test]
    fn installs_the_php_shim_and_the_composer_wrapper() {
        let temp = install_with_fake_shim();

        let php = temp.path().join(format!("php{EXE_EXT}"));
        assert_eq!(std::fs::read(php).unwrap(), b"fake shim binary");
        let composer = temp.path().join(COMPOSER_WRAPPER.0);
        assert_eq!(
            std::fs::read_to_string(composer).unwrap(),
            COMPOSER_WRAPPER.1
        );
    }

    /// A copy, not a hard link: overwriting `fadogen-shim` at an app update
    /// must not rewrite a `php` some process is running, which Windows refuses.
    #[cfg(unix)]
    #[test]
    fn the_php_shim_is_a_copy_of_its_source() {
        use std::os::unix::fs::MetadataExt;
        let temp = install_with_fake_shim();

        let ino = |name: &str| std::fs::metadata(temp.path().join(name)).unwrap().ino();
        assert_ne!(ino("php"), ino("fadogen-shim"));
    }

    #[test]
    fn test_install_shims_skips_missing_source() {
        let temp = TempDir::new().unwrap();

        install_all_shims(temp.path()).unwrap();

        assert!(!temp.path().join(format!("php{EXE_EXT}")).exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_composer_wrapper_is_an_executable_php_script() {
        use std::os::unix::fs::PermissionsExt;
        let temp = TempDir::new().unwrap();

        install_composer_wrapper(temp.path()).unwrap();

        let wrapper = temp.path().join("composer");
        let content = std::fs::read_to_string(&wrapper).unwrap();
        assert!(content.starts_with("#!/usr/bin/env php\n"));
        assert!(content.contains("require __DIR__ . '/composer.phar'"));
        let mode = std::fs::metadata(&wrapper).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    /// The composer download leaves the raw PHAR under the wrapper's name.
    #[test]
    fn restores_the_composer_wrapper_over_the_extracted_phar() {
        let temp = TempDir::new().unwrap();
        let wrapper = temp.path().join(COMPOSER_WRAPPER.0);
        std::fs::write(&wrapper, b"<raw phar>").unwrap();

        install_composer_wrapper(temp.path()).unwrap();

        assert_eq!(
            std::fs::read_to_string(wrapper).unwrap(),
            COMPOSER_WRAPPER.1
        );
    }
}
