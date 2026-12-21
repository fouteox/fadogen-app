//! Replacement of the files the app owns outside its database: the bundled
//! binaries and Composer phar, the `php` shim, the composer wrapper and the
//! shell setup scripts.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

/// The credential cache is process-local. Only one running instance may
/// migrate, recover or change a given profile. The OS releases this lock
/// even after a hard kill. Never unlink the file while a holder can exist.
#[derive(Debug)]
pub struct ProfileLock {
    _file: File,
}

impl ProfileLock {
    pub fn acquire(directory: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(directory)?;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("profile.lock"))?;
        // A relaunch can briefly overlap the outgoing process.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _file: file }),
                Err(std::fs::TryLockError::Error(error)) => return Err(error),
                Err(std::fs::TryLockError::WouldBlock) => {
                    if std::time::Instant::now() >= deadline {
                        return Err(io::Error::new(
                            io::ErrorKind::WouldBlock,
                            "Fadogen is already running with this profile",
                        ));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
    }
}

/// Keep the previous export until the replacement has been fully written.
/// Never move a user file aside on a failed rename, even on Windows.
pub fn save_export(target: &Path, contents: &[u8]) -> io::Result<()> {
    stage_export(target, |file| file.write_all(contents))
}

fn stage_export(target: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let dir = target
        .parent()
        .ok_or_else(|| io::Error::other("Missing export directory"))?;
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    write(staged.as_file_mut())?;
    staged.as_file().sync_all()?;
    staged.persist(target).map_err(|error| error.error)?;
    Ok(())
}

/// Whether an installed file must be runnable.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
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
pub fn install_file(target: &Path, contents: &[u8], mode: Mode) -> io::Result<bool> {
    if std::fs::read(target).is_ok_and(|current| current == contents) {
        return repair_mode(target, mode);
    }
    replace(target, mode, |staged| staged.write_all(contents))
}

/// Puts a copy of the file at `source` at `target` with `mode` unless
/// `target` already holds the same bytes, and reports whether it changed
/// anything. The comparison streams both files and stops at the first
/// difference, so a large binary is never held in memory. The copy is
/// staged and renamed like [`install_file`].
pub fn install_copy(source: &Path, target: &Path, mode: Mode) -> io::Result<bool> {
    if same_contents(source, target)? {
        return repair_mode(target, mode);
    }
    let mut source = File::open(source)?;
    replace(target, mode, |staged| {
        io::copy(&mut source, staged).map(drop)
    })
}

/// Whether `target` exists and holds the bytes of `source`. Files of
/// different lengths differ without a read.
fn same_contents(source: &Path, target: &Path) -> io::Result<bool> {
    let mut target = match File::open(target) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let mut source = File::open(source)?;
    if source.metadata()?.len() != target.metadata()?.len() {
        return Ok(false);
    }

    const CHUNK: usize = 64 * 1024;
    let (mut left, mut right) = (vec![0; CHUNK], vec![0; CHUNK]);
    loop {
        let read = source.read(&mut left)?;
        if read == 0 {
            // Equal lengths: the target ends here too, unless it grew since.
            return Ok(target.read(&mut right[..1])? == 0);
        }
        match target.read_exact(&mut right[..read]) {
            // The target shrank since its length was read.
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            other => other?,
        }
        if left[..read] != right[..read] {
            return Ok(false);
        }
    }
}

/// Stages the bytes `write` produces next to `target`, with `mode`, then
/// renames them over `target`.
fn replace(
    target: &Path,
    mode: Mode,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<bool> {
    let dir = target
        .parent()
        .ok_or_else(|| io::Error::other(format!("{} has no parent", target.display())))?;
    std::fs::create_dir_all(dir)?;

    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    write(staged.as_file_mut())?;
    #[cfg(unix)]
    staged.as_file().set_permissions(mode.permissions())?;
    #[cfg(not(unix))]
    let _ = mode;

    // One rename replaces a copy nothing holds, so the path never goes
    // missing. Only a copy a running process maps is refused, and only that
    // one is set aside first.
    #[cfg(windows)]
    let staged = match staged.persist(target) {
        Ok(_) => {
            remove_set_aside(target);
            return Ok(true);
        }
        Err(refused) => refused.file,
    };
    #[cfg(windows)]
    let set_aside = move_aside(target)?;
    staged.persist(target).map_err(|e| e.error)?;
    // Gone at once when nothing runs it, removed at a later replacement
    // otherwise, so a binary replaced months apart leaves no copy behind.
    #[cfg(windows)]
    if let Some(old) = set_aside {
        let _ = std::fs::remove_file(old);
    }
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
/// copies set aside earlier are removed once nothing runs them. Returns the
/// name the current copy moved to, if there was one.
#[cfg(any(windows, test))]
fn move_aside(target: &Path) -> io::Result<Option<std::path::PathBuf>> {
    let (Some(dir), Some(name)) = (target.parent(), target.file_name().and_then(|n| n.to_str()))
    else {
        return Ok(None);
    };
    let prefix = format!("{name}.");
    remove_set_aside(target);
    if !target.exists() {
        return Ok(None);
    }
    let (_, set_aside) = tempfile::Builder::new()
        .prefix(&prefix)
        .suffix(".old")
        .make_in(dir, |path| std::fs::rename(target, path))?
        .keep()
        .map_err(|e| e.error)?;
    Ok(Some(set_aside))
}

/// Removes the copies of `target` set aside by earlier replacements that
/// nothing runs any more. One a process still runs stays, and goes at a
/// later replacement.
#[cfg(any(windows, test))]
fn remove_set_aside(target: &Path) {
    let (Some(dir), Some(name)) = (target.parent(), target.file_name().and_then(|n| n.to_str()))
    else {
        return;
    };
    let prefix = format!("{name}.");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let set_aside = entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".old"));
        if set_aside {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_process_can_own_a_profile_until_it_exits() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("first");
        let guard = ProfileLock::acquire(&profile).unwrap();
        let _other = ProfileLock::acquire(&temp.path().join("second")).unwrap();
        assert_eq!(
            ProfileLock::acquire(&profile).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(guard);
        let _reopened = ProfileLock::acquire(&profile).unwrap();
    }

    #[test]
    fn failed_export_preserves_the_previous_backup_and_removes_partial_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("user.fadogen");
        std::fs::write(&target, b"previous").unwrap();
        let error = stage_export(&target, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::from(io::ErrorKind::StorageFull))
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert_eq!(std::fs::read(&target).unwrap(), b"previous");
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn replacing_an_export_keeps_other_links_intact() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("user.fadogen");
        let archive = temp.path().join("archive.fadogen");
        std::fs::write(&target, b"previous").unwrap();
        std::fs::hard_link(&target, &archive).unwrap();
        save_export(&target, b"replacement").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"replacement");
        assert_eq!(std::fs::read(&archive).unwrap(), b"previous");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(target).unwrap().permissions().mode() & 0o077,
                0
            );
        }
    }

    #[test]
    fn an_export_refused_at_rename_leaves_no_temporary_file() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("folder");
        std::fs::create_dir(&target).unwrap();
        assert!(save_export(&target, b"replacement").is_err());
        assert!(target.is_dir());
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
    }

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
        let second = move_aside(&target).unwrap().expect("a copy to set aside");

        assert!(!target.exists());
        let set_aside: Vec<_> = std::fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(set_aside.len(), 1, "the first copy is removed once free");
        assert!(set_aside[0].starts_with("php.exe.") && set_aside[0].ends_with(".old"));
        assert_eq!(second, temp.path().join(&set_aside[0]));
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
    /// A rebuilt resource reaches the app data even when the app version
    /// did not change, which is every launch of a development build.
    #[test]
    fn a_copy_replaces_a_stale_one() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("resource");
        let target = temp.path().join("bin").join("fadogen-shim");
        std::fs::write(&source, b"old shim").unwrap();
        assert!(install_copy(&source, &target, Mode::Executable).unwrap());

        std::fs::write(&source, b"new shim, rebuilt").unwrap();

        assert!(install_copy(&source, &target, Mode::Executable).unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"new shim, rebuilt");
    }

    /// Lengths alone cannot tell these apart.
    #[test]
    fn a_copy_of_equal_length_and_other_bytes_is_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("resource");
        let target = temp.path().join("caddy");
        let mut bytes = vec![7u8; 200 * 1024];
        std::fs::write(&target, &bytes).unwrap();
        *bytes.last_mut().unwrap() = 8;
        std::fs::write(&source, &bytes).unwrap();

        assert!(install_copy(&source, &target, Mode::Executable).unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), bytes);
    }

    #[cfg(unix)]
    #[test]
    fn an_identical_copy_is_left_untouched() {
        use std::os::unix::fs::MetadataExt;
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("resource");
        let target = temp.path().join("mailpit");
        std::fs::write(&source, vec![3u8; 300 * 1024]).unwrap();
        install_copy(&source, &target, Mode::Executable).unwrap();
        let before = std::fs::metadata(&target).unwrap().ino();

        assert!(!install_copy(&source, &target, Mode::Executable).unwrap());
        assert_eq!(std::fs::metadata(&target).unwrap().ino(), before);
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_is_executable() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("resource");
        let target = temp.path().join("cloudflared");
        std::fs::write(&source, b"binary").unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o600)).unwrap();

        install_copy(&source, &target, Mode::Executable).unwrap();

        let mode = std::fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    #[test]
    fn a_missing_resource_is_an_error() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("caddy");
        std::fs::write(&target, b"binary").unwrap();

        let error =
            install_copy(&temp.path().join("absent"), &target, Mode::Executable).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(std::fs::read(&target).unwrap(), b"binary");
    }
}
