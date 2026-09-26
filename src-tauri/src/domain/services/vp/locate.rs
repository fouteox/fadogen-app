//! Locates the `vp` entrypoint through vite-plus's public contract: its
//! installers put the bin directory on the user's `PATH`.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// Returns the `vp` executable found on `process_path`, or else on the user's
/// configured `PATH` produced by `user_path`.
pub fn locate_vp(
    process_path: Option<&OsStr>,
    user_path: impl FnOnce() -> Option<OsString>,
) -> Option<PathBuf> {
    process_path
        .and_then(find_vp_in)
        .or_else(|| find_vp_in(&user_path()?))
}

/// Finds the first `vp` executable on a `PATH` value, keeping the entry's path
/// as listed (a symlink in vite-plus's bin directory stays unresolved).
fn find_vp_in(path: &OsStr) -> Option<PathBuf> {
    let cwd = std::env::current_dir().unwrap_or_default();
    which::which_in("vp", Some(path), cwd).ok()
}

#[cfg(all(test, unix))]
mod tests {
    use super::locate_vp;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    fn install_executable(dir: &Path, name: &str) -> PathBuf {
        install_script(dir, name, "#!/bin/sh\n")
    }

    fn install_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn finds_vp_on_the_process_path() {
        let root = tempfile::tempdir().unwrap();
        let empty = root.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let bin = root.path().join("vite-plus/bin");
        let vp = install_executable(&bin, "vp");
        let path = std::env::join_paths([empty, bin]).unwrap();

        assert_eq!(locate_vp(Some(&path), || None), Some(vp));
    }

    #[test]
    fn falls_back_to_the_user_path_when_the_process_path_is_stale() {
        let root = tempfile::tempdir().unwrap();
        let stale = root.path().join("stale-bin");
        std::fs::create_dir_all(&stale).unwrap();
        let bin = root.path().join("vite-plus/bin");
        let vp = install_executable(&bin, "vp");

        assert_eq!(
            locate_vp(Some(stale.as_os_str()), || Some(
                bin.clone().into_os_string()
            )),
            Some(vp)
        );
    }
}
