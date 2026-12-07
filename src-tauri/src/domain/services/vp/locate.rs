//! Locates the `vp` entrypoint through vite-plus's public contract: its
//! installers put the bin directory on the user's `PATH`.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Returns the global `vp` executable found on `process_path`, or else on the
/// user's configured `PATH` produced by `user_path`.
pub fn locate_vp(
    process_path: Option<&OsStr>,
    user_path: impl FnOnce() -> Option<OsString>,
) -> Option<PathBuf> {
    process_path
        .and_then(find_vp_in)
        .or_else(|| find_vp_in(&user_path()?))
}

/// Finds the first global `vp` executable on a `PATH` value, keeping the
/// entry's path as listed (a symlink in vite-plus's bin directory stays
/// unresolved).
///
/// A `vp` inside a `node_modules` tree is a project's own copy, which a
/// package script or a terminal opened in that project can put first on the
/// `PATH`. That copy refuses the `env` commands the app runs, so it is passed
/// over for the next one.
fn find_vp_in(path: &OsStr) -> Option<PathBuf> {
    let cwd = std::env::current_dir().unwrap_or_default();
    which::which_in_all("vp", Some(path), cwd)
        .ok()?
        .find(|candidate| !in_node_modules(candidate))
}

fn in_node_modules(candidate: &Path) -> bool {
    candidate
        .components()
        .any(|component| component.as_os_str() == "node_modules")
}

#[cfg(test)]
mod tests {
    use super::in_node_modules;
    use std::path::Path;

    #[test]
    fn a_project_copy_lives_under_node_modules() {
        assert!(in_node_modules(Path::new("/work/app/node_modules/.bin/vp")));
        assert!(in_node_modules(Path::new(
            "/work/app/node_modules/vite-plus/bin/vp"
        )));
        assert!(!in_node_modules(Path::new("/home/dev/.vite-plus/bin/vp")));
        assert!(!in_node_modules(Path::new("/work/node_modules_old/bin/vp")));
    }

    #[cfg(windows)]
    #[test]
    fn a_project_copy_lives_under_node_modules_on_windows() {
        assert!(in_node_modules(Path::new(
            r"C:\work\app\node_modules\.bin\vp.exe"
        )));
        assert!(!in_node_modules(Path::new(
            r"C:\Users\dev\.vite-plus\bin\vp.exe"
        )));
    }
}

#[cfg(all(test, unix))]
mod unix_tests {
    use super::locate_vp;
    use std::path::{Path, PathBuf};

    fn install_executable(dir: &Path, name: &str) -> PathBuf {
        install_script(dir, name, "#!/bin/sh\n")
    }

    fn install_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        crate::shared::test_exec::write_executable(&path, body, 0o755);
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

    #[test]
    fn passes_over_a_project_copy_ahead_of_the_global_cli() {
        // `vp run` and a terminal inside a project put the project's
        // node_modules/.bin first.
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("app/node_modules/.bin");
        install_executable(&project, "vp");
        let bin = root.path().join("vite-plus/bin");
        let vp = install_executable(&bin, "vp");
        let path = std::env::join_paths([project, bin]).unwrap();

        assert_eq!(locate_vp(Some(&path), || None), Some(vp));
    }

    #[test]
    fn a_project_copy_alone_is_no_install() {
        // Only the user's PATH can still hold the global CLI.
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("app/node_modules/.bin");
        install_executable(&project, "vp");
        let bin = root.path().join("vite-plus/bin");

        assert_eq!(locate_vp(Some(project.as_os_str()), || None), None);
        let vp = install_executable(&bin, "vp");
        assert_eq!(
            locate_vp(Some(project.as_os_str()), || Some(
                bin.clone().into_os_string()
            )),
            Some(vp)
        );
    }
}
