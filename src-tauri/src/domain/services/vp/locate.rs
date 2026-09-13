//! Locates the `vp` entrypoint through vite-plus's public contract: its
//! installers put the bin directory on the user's `PATH`.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
#[cfg(unix)]
use std::{path::Path, time::Duration};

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

/// Reads the `PATH` that `shell` configures as an interactive login shell,
/// without touching this process's environment. Returns `None` when the shell
/// fails or does not answer within `timeout`.
#[cfg(unix)]
pub fn login_shell_path(shell: &Path, timeout: Duration) -> Option<OsString> {
    use std::io::Read;
    use std::os::unix::ffi::OsStringExt;
    use std::process::Stdio;
    use std::time::Instant;

    const MARKER: &str = "__FADOGEN_LOGIN_PATH__";
    let mut child = crate::infra::command::silent_cmd(shell)
        .arg("-ilc")
        .arg(format!("printf '{MARKER}%s{MARKER}' \"$PATH\""))
        // Keeps Oh My Zsh from blocking on its update prompt.
        .env("DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    // Drain stdout on its own thread so a chatty profile cannot fill the pipe
    // and stall the shell before it exits.
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        stdout.read_to_end(&mut buffer).map(|_| buffer)
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            // Timed out or unwaitable: stop the shell and abandon the reader,
            // which a process spawned by the profile may keep blocked.
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }

    let stdout = String::from_utf8(reader.join().ok()?.ok()?).ok()?;
    let (_, rest) = stdout.split_once(MARKER)?;
    let (path, _) = rest.split_once(MARKER)?;
    Some(OsString::from_vec(path.as_bytes().to_vec()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::{locate_vp, login_shell_path};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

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

    #[test]
    fn reads_the_path_configured_by_the_login_shell() {
        let root = tempfile::tempdir().unwrap();
        // Stands in for a user shell: profile noise on stdout, then the command
        // it was asked to run (`-ilc <command>`) under the configured PATH.
        let shell = install_script(
            root.path(),
            "fake-shell",
            "#!/bin/sh\necho 'Welcome back!'\nPATH=/opt/vite-plus/bin:/usr/bin:/bin\nexport PATH\neval \"$2\"\n",
        );

        assert_eq!(
            login_shell_path(&shell, Duration::from_secs(5)),
            Some("/opt/vite-plus/bin:/usr/bin:/bin".into())
        );
    }

    #[test]
    fn gives_up_on_a_login_shell_that_does_not_answer_in_time() {
        let root = tempfile::tempdir().unwrap();
        // A profile that blocks (network call, prompt waiting for input).
        let shell = install_script(
            root.path(),
            "slow-shell",
            "#!/bin/sh\nsleep 3\neval \"$2\"\n",
        );

        let started = std::time::Instant::now();
        let path = login_shell_path(&shell, Duration::from_millis(200));

        assert_eq!(path, None);
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
