//! Replacement of the files the app owns outside its database: the `php`
//! shim, the composer wrapper and the shell setup scripts.

use std::io::{self, Write};
use std::path::Path;

/// Whether an installed file must be runnable.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Executable,
    Regular,
}

impl Mode {
    /// The Unix permissions of a file installed with this mode.
    #[cfg(unix)]
    fn permissions(self) -> std::fs::Permissions {
        use std::os::unix::fs::PermissionsExt;
        std::fs::Permissions::from_mode(match self {
            Mode::Executable => 0o755,
            Mode::Regular => 0o644,
        })
    }
}

/// Puts `contents` at `target` with `mode` unless it already holds them, and
/// reports whether it changed anything. The new file is staged next to the
/// target and renamed over it, so a reader never sees a partial file and a
/// hard link sharing the old one is left alone.
pub(super) fn install_file(target: &Path, contents: &[u8], mode: Mode) -> io::Result<bool> {
    if std::fs::read(target).is_ok_and(|current| current == contents) {
        return repair_mode(target, mode);
    }
    let dir = target
        .parent()
        .ok_or_else(|| io::Error::other(format!("{} has no parent", target.display())))?;
    std::fs::create_dir_all(dir)?;

    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    staged.write_all(contents)?;
    #[cfg(unix)]
    staged.as_file().set_permissions(mode.permissions())?;

    #[cfg(windows)]
    move_aside(target)?;
    staged.persist(target).map_err(|e| e.error)?;
    Ok(true)
}

/// Restores the mode of a file whose contents are already right: a copy of
/// the app data that drops Unix modes keeps the bytes but not the
/// executable bit.
#[cfg(unix)]
fn repair_mode(target: &Path, mode: Mode) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    let wanted = mode.permissions();
    if std::fs::metadata(target)?.permissions().mode() & 0o777 == wanted.mode() {
        return Ok(false);
    }
    std::fs::set_permissions(target, wanted)?;
    Ok(true)
}

/// Windows runs a file by its extension and has no mode to repair.
#[cfg(not(unix))]
fn repair_mode(_target: &Path, _mode: Mode) -> io::Result<bool> {
    Ok(false)
}

/// Windows refuses to replace or delete a file a running process maps,
/// `php.exe` while a PHP started through it runs, but lets it be renamed.
/// The current copy moves to a name of its own, `<name>.<random>.old`, so a
/// PHP that outlives several replacements never blocks the next one; the
/// copies set aside earlier are removed once nothing runs them.
#[cfg(any(windows, test))]
fn move_aside(target: &Path) -> io::Result<()> {
    let (Some(dir), Some(name)) = (target.parent(), target.file_name().and_then(|n| n.to_str()))
    else {
        return Ok(());
    };
    let prefix = format!("{name}.");
    for entry in std::fs::read_dir(dir)?.flatten() {
        let set_aside = entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".old"));
        if set_aside {
            // Fails while a process still runs it, retried at the next replacement.
            let _ = std::fs::remove_file(entry.path());
        }
    }
    if !target.exists() {
        return Ok(());
    }
    tempfile::Builder::new()
        .prefix(&prefix)
        .suffix(".old")
        .make_in(dir, |path| std::fs::rename(target, path))?
        .keep()
        .map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_missing_file_and_its_directory() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("nested").join("env");

        assert!(install_file(&target, b"one", Mode::Regular).unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"one");
    }

    #[test]
    fn replaces_different_contents() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("env");
        std::fs::write(&target, b"old").unwrap();

        assert!(install_file(&target, b"new", Mode::Regular).unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
    }

    #[cfg(unix)]
    #[test]
    fn leaves_identical_contents_untouched() {
        use std::os::unix::fs::MetadataExt;
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("php");
        install_file(&target, b"shim", Mode::Executable).unwrap();
        let before = std::fs::metadata(&target).unwrap().ino();

        assert!(!install_file(&target, b"shim", Mode::Executable).unwrap());
        assert_eq!(std::fs::metadata(&target).unwrap().ino(), before);
    }

    #[test]
    fn does_not_write_through_a_hard_link() {
        let temp = tempfile::tempdir().unwrap();
        let shared = temp.path().join("fadogen-shim");
        let target = temp.path().join("composer");
        std::fs::write(&shared, b"binary").unwrap();
        std::fs::hard_link(&shared, &target).unwrap();

        install_file(&target, b"wrapper", Mode::Executable).unwrap();

        assert_eq!(std::fs::read(&shared).unwrap(), b"binary");
        assert_eq!(std::fs::read(&target).unwrap(), b"wrapper");
    }

    /// Each replaced copy is set aside under its own name, so a copy a
    /// process still runs never blocks the next replacement.
    #[test]
    fn sets_each_replaced_copy_aside_under_its_own_name() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("php.exe");
        std::fs::write(&target, b"first").unwrap();
        move_aside(&target).unwrap();
        std::fs::write(&target, b"second").unwrap();
        move_aside(&target).unwrap();

        assert!(!target.exists());
        let set_aside: Vec<_> = std::fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(set_aside.len(), 1, "the first copy is removed once free");
        assert!(set_aside[0].starts_with("php.exe.") && set_aside[0].ends_with(".old"));
        assert_eq!(
            std::fs::read(temp.path().join(&set_aside[0])).unwrap(),
            b"second"
        );
    }

    /// Restoring app data with a tool that drops Unix modes keeps the bytes.
    #[cfg(unix)]
    #[test]
    fn repairs_a_lost_executable_mode() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("php");
        install_file(&target, b"shim", Mode::Executable).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();

        assert!(install_file(&target, b"shim", Mode::Executable).unwrap());
        let mode = std::fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    #[cfg(unix)]
    #[test]
    fn sets_the_mode() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let executable = temp.path().join("php");
        let regular = temp.path().join("env");

        install_file(&executable, b"x", Mode::Executable).unwrap();
        install_file(&regular, b"x", Mode::Regular).unwrap();

        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&executable), 0o755);
        assert_eq!(mode(&regular), 0o644);
    }
}
