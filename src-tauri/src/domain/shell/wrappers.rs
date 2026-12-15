//! Shim installation for PATH integration.
//!
//! Installs a copy of the fadogen-shim binary as `php` to enable
//! version-aware PHP routing on all platforms.
//!
//! Composer uses a special wrapper script instead of a shim because
//! Symfony CLI's `isPHPScript()` inspects the file content and rejects
//! native binaries.

use crate::domain::services::error::ServiceError;
use crate::infra::files::{Mode, install_file};
use std::path::Path;

type Result<T> = crate::domain::services::error::Result<T>;

#[cfg(windows)]
const EXE_EXT: &str = ".exe";
#[cfg(not(windows))]
const EXE_EXT: &str = "";

/// A PHP script with a `#!/usr/bin/env php` shebang that requires
/// composer.phar from the storage, `<app_data>/bin` seen from
/// `<app_data>/shell/bin`, which passes Symfony CLI's `isPHPScript()`
/// content check.
#[cfg(unix)]
const COMPOSER_WRAPPER: (&str, &str, Mode) = (
    "composer",
    "#!/usr/bin/env php\n<?php\nrequire __DIR__ . '/../../bin/composer.phar';\n",
    Mode::Executable,
);

/// A batch script that runs composer.phar from the storage with the
/// `php.exe` shim beside it, as the `composer.bat` of Composer's Windows
/// installer does; Symfony CLI recognizes `composer.cmd` and resolves it to
/// the `.phar`. Delayed expansion stays off so a `!` in a path or argument
/// is passed as is.
#[cfg(any(windows, test))]
const COMPOSER_CMD: &str = "@echo off\r\nsetlocal DisableDelayedExpansion\r\n\"%~dp0php.exe\" \"%~dp0..\\..\\bin\\composer.phar\" %*\r\n";

/// Windows runs the batch script by its extension, so it has no executable
/// mode.
#[cfg(windows)]
const COMPOSER_WRAPPER: (&str, &str, Mode) = ("composer.cmd", COMPOSER_CMD, Mode::Regular);

/// Installs the `php` shim, a copy of the `fadogen-shim` found in the
/// `storage` directory, and the composer wrapper into `shims_dir`.
pub fn install_all_shims(storage: &Path, shims_dir: &Path) -> Result<()> {
    let shim_source = storage.join(format!("fadogen-shim{EXE_EXT}"));

    // Skip if shim doesn't exist yet (will be installed on first build)
    if !shim_source.exists() {
        log::debug!(
            "[Shell] Shim not found at {}, skipping installation",
            shim_source.display()
        );
        return Ok(());
    }

    let shim = std::fs::read(&shim_source)?;
    install_shim(&shim, shims_dir, "php")?;
    if storage
        .join("go/bin")
        .join(format!("go{EXE_EXT}"))
        .is_file()
    {
        install_shim(&shim, shims_dir, "go")?;
    }
    install_composer_wrapper(shims_dir)
}

fn install_shim(shim: &[u8], shims_dir: &Path, name: &str) -> Result<()> {
    let target = shims_dir.join(format!("{name}{EXE_EXT}"));
    if install_file(&target, shim, Mode::Executable).map_err(|e| {
        ServiceError::Shell(format!("Failed to install shim {}: {e}", target.display()))
    })? {
        log::debug!("[Shell] Installed shim: {}", target.display());
    }

    Ok(())
}

/// Installs the composer wrapper script into `shims_dir`.
fn install_composer_wrapper(shims_dir: &Path) -> Result<()> {
    let (name, content, mode) = COMPOSER_WRAPPER;
    let target = shims_dir.join(name);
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
    use crate::infra::paths;
    use std::path::PathBuf;
    use tempfile::TempDir;

    /// An app data root with its storage and PATH directories.
    struct Layout {
        _root: TempDir,
        storage: PathBuf,
        shims: PathBuf,
    }

    fn layout() -> Layout {
        let root = TempDir::new().unwrap();
        let storage = paths::bin_dir_in(root.path());
        let shims = paths::shims_dir_in(root.path());
        std::fs::create_dir_all(&storage).unwrap();
        Layout {
            _root: root,
            storage,
            shims,
        }
    }

    fn install_with_fake_shim() -> Layout {
        let layout = layout();
        let source = layout.storage.join(format!("fadogen-shim{EXE_EXT}"));
        std::fs::write(&source, b"fake shim binary").unwrap();
        install_all_shims(&layout.storage, &layout.shims).unwrap();
        layout
    }

    /// A terminal finds only `php` and `composer` there, never a binary of
    /// the storage such as `caddy` or `cloudflared`.
    #[test]
    fn the_path_directory_holds_only_php_and_the_composer_wrapper() {
        let layout = layout();
        assert_ne!(layout.storage, layout.shims);
        for name in [
            format!("fadogen-shim{EXE_EXT}"),
            format!("caddy{EXE_EXT}"),
            format!("cloudflared{EXE_EXT}"),
            format!("mailpit{EXE_EXT}"),
            "composer.phar".to_string(),
            "php.default".to_string(),
        ] {
            std::fs::write(layout.storage.join(name), b"stored").unwrap();
        }

        install_all_shims(&layout.storage, &layout.shims).unwrap();

        let mut names: Vec<String> = std::fs::read_dir(&layout.shims)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        #[cfg(unix)]
        assert_eq!(names, ["composer", "php"]);
        #[cfg(windows)]
        assert_eq!(names, ["composer.cmd", "php.exe"]);
    }

    #[test]
    fn installs_the_php_shim_and_the_composer_wrapper() {
        let layout = install_with_fake_shim();

        let php = layout.shims.join(format!("php{EXE_EXT}"));
        assert_eq!(std::fs::read(php).unwrap(), b"fake shim binary");
        let composer = layout.shims.join(COMPOSER_WRAPPER.0);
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
        let layout = install_with_fake_shim();

        let ino = |path: PathBuf| std::fs::metadata(path).unwrap().ino();
        assert_ne!(
            ino(layout.shims.join("php")),
            ino(layout.storage.join("fadogen-shim"))
        );
    }

    #[test]
    fn test_install_shims_skips_missing_source() {
        let layout = layout();

        install_all_shims(&layout.storage, &layout.shims).unwrap();

        assert!(!layout.shims.join(format!("php{EXE_EXT}")).exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_composer_wrapper_is_an_executable_php_script() {
        use std::os::unix::fs::PermissionsExt;
        let layout = layout();

        install_composer_wrapper(&layout.shims).unwrap();

        let wrapper = layout.shims.join("composer");
        let content = std::fs::read_to_string(&wrapper).unwrap();
        assert!(content.starts_with("#!/usr/bin/env php\n"));
        let mode = std::fs::metadata(&wrapper).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    /// Played by a real `php` when one runs, as Symfony CLI and the user do.
    #[cfg(unix)]
    #[test]
    fn the_composer_wrapper_runs_the_stored_phar() {
        let layout = layout();
        std::fs::write(
            layout.storage.join("composer.phar"),
            "<?php echo 'stored phar';",
        )
        .unwrap();
        install_composer_wrapper(&layout.shims).unwrap();

        let run = std::process::Command::new("php")
            .arg(layout.shims.join("composer"))
            .output();
        let Ok(output) = run else {
            eprintln!("no php to run the composer wrapper with, skipped");
            return;
        };
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "stored phar");
    }

    /// `composer.cmd` names its files from `%~dp0`, its own directory with a
    /// trailing `\`: `php.exe` beside it and `composer.phar` in the storage.
    #[test]
    fn the_windows_composer_wrapper_runs_the_stored_phar_with_the_shim() {
        let layout = layout();
        let resolve = |argument: &str| {
            let relative = argument.strip_prefix("%~dp0").unwrap();
            relative
                .split('\\')
                .fold(layout.shims.clone(), |mut path, part| {
                    if part == ".." {
                        path.pop();
                    } else {
                        path.push(part);
                    }
                    path
                })
        };
        let command = COMPOSER_CMD.lines().nth(2).unwrap();
        let arguments: Vec<&str> = command.split('"').collect();

        assert_eq!(resolve(arguments[1]), layout.shims.join("php.exe"));
        assert_eq!(resolve(arguments[3]), layout.storage.join("composer.phar"));
        assert_eq!(arguments[4], " %*");
    }
}
