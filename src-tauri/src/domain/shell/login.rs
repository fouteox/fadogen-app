//! The user's login shell and what it configures.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The user's login shell: `$SHELL`, else the account's shell from the user
/// database, which a desktop session may not export, else the platform
/// default.
pub fn login_shell() -> PathBuf {
    pick_login_shell(std::env::var_os("SHELL"), account_shell)
}

fn pick_login_shell(
    shell_env: Option<OsString>,
    account_shell: impl FnOnce() -> Option<PathBuf>,
) -> PathBuf {
    shell_env
        .filter(|shell| !shell.is_empty())
        .map(PathBuf::from)
        .or_else(account_shell)
        .unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                "/bin/zsh".into()
            } else {
                "/bin/sh".into()
            }
        })
}

/// The shell recorded for the current user in the user database.
fn account_shell() -> Option<PathBuf> {
    let user = nix::unistd::User::from_uid(nix::unistd::Uid::current()).ok()??;
    (!user.shell.as_os_str().is_empty()).then_some(user.shell)
}

/// Reads the environment variable `name` as `shell` configures it when run
/// with `flags`, `-ilc` for an interactive login shell or `-fc` for a zsh
/// that reads no user file, without touching this process's environment.
/// Returns `None` when the variable is empty or unset, or when the shell
/// fails or does not answer within `timeout`.
pub fn login_shell_var(
    shell: &Path,
    flags: &str,
    name: &str,
    timeout: Duration,
) -> Option<OsString> {
    // `$NAME`, not `${NAME}`: fish rejects braces around a variable.
    ask_shell(
        shell,
        flags,
        |marker| format!("printf '{marker}%s{marker}' \"${name}\""),
        timeout,
    )
}

/// Runs `shell` with `flags` and the command `print` builds, which must
/// print its answer between two copies of the marker it is given, so that
/// what the startup files print around it is ignored. Returns `None` when
/// the answer is empty, or when the shell fails or does not answer within
/// `timeout`.
pub(super) fn ask_shell(
    shell: &Path,
    flags: &str,
    print: impl FnOnce(&str) -> String,
    timeout: Duration,
) -> Option<OsString> {
    use std::io::Read;
    use std::os::unix::ffi::OsStringExt;
    use std::process::Stdio;
    use std::time::Instant;

    const MARKER: &str = "__FADOGEN_SHELL_ANSWER__";
    let mut child = crate::infra::command::silent_cmd(shell)
        .arg(flags)
        .arg(print(MARKER))
        // Keeps Oh My Zsh from blocking on its update prompt.
        .env("DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    // Stdout is drained on this thread while the shell runs, so a chatty
    // profile cannot fill the pipe and stall it. A process the profile starts
    // in the background can hold the pipe open long after the shell exits,
    // so the answer is taken once complete rather than at end of file, and
    // returning drops the read end: nothing is left blocked on it.
    let mut stdout = child.stdout.take()?;
    let deadline = Instant::now() + timeout;
    let mut output = Vec::new();
    let mut open = true;
    let mut status = None;
    loop {
        if open && readable_within(&stdout, Duration::from_millis(20)) {
            let mut buffer = [0; 4096];
            match stdout.read(&mut buffer) {
                Ok(0) | Err(_) => open = false,
                Ok(read) => output.extend_from_slice(&buffer[..read]),
            }
        } else if !open {
            std::thread::sleep(Duration::from_millis(20));
        }

        if status.is_none() {
            status = child.try_wait().ok().flatten();
        }
        match status {
            Some(status) if !status.success() => return None,
            Some(_) => {
                if let Some(value) = between_markers(&output, MARKER.as_bytes()) {
                    return (!value.is_empty()).then(|| OsString::from_vec(value.to_vec()));
                }
                if !open {
                    return None;
                }
            }
            None => {}
        }
        if Instant::now() >= deadline {
            if status.is_none() {
                let _ = child.kill();
                let _ = child.wait();
            }
            return None;
        }
    }
}

/// Whether `stdout` has data or end of file to read within `timeout`.
fn readable_within(stdout: &std::process::ChildStdout, timeout: Duration) -> bool {
    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    use std::os::fd::AsFd;

    let timeout = PollTimeout::try_from(timeout).unwrap_or(PollTimeout::ZERO);
    let mut fds = [PollFd::new(stdout.as_fd(), PollFlags::POLLIN)];
    poll(&mut fds, timeout).is_ok_and(|ready| ready > 0)
}

/// The bytes between the first two occurrences of `marker` in `output`.
fn between_markers<'a>(output: &'a [u8], marker: &[u8]) -> Option<&'a [u8]> {
    let start = find(output, marker)? + marker.len();
    let end = start + find(&output[start..], marker)?;
    Some(&output[start..end])
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn install_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn the_shell_variable_wins() {
        assert_eq!(
            pick_login_shell(Some("/bin/zsh".into()), || Some("/bin/bash".into())),
            Path::new("/bin/zsh")
        );
    }

    #[test]
    fn without_the_variable_the_account_shell_is_used() {
        assert_eq!(
            pick_login_shell(None, || Some("/usr/bin/fish".into())),
            Path::new("/usr/bin/fish")
        );
        assert_eq!(
            pick_login_shell(Some("".into()), || Some("/usr/bin/fish".into())),
            Path::new("/usr/bin/fish")
        );
    }

    #[test]
    fn the_account_database_names_a_shell() {
        assert!(account_shell().is_some_and(|shell| shell.is_absolute()));
    }

    #[test]
    fn reads_a_variable_configured_by_the_login_shell() {
        let root = tempfile::tempdir().unwrap();
        // Stands in for a user shell: profile noise on stdout, then the command
        // it was asked to run by `-ilc <command>`, under the configured variables.
        let shell = install_script(
            root.path(),
            "fake-shell",
            "#!/bin/sh\necho 'Welcome back!'\nPATH=/opt/vite-plus/bin:/usr/bin:/bin\nZDOTDIR='/home/me/.config/zsh'\nexport PATH ZDOTDIR\neval \"$2\"\n",
        );

        assert_eq!(
            login_shell_var(&shell, "-ilc", "PATH", Duration::from_secs(5)),
            Some("/opt/vite-plus/bin:/usr/bin:/bin".into())
        );
        assert_eq!(
            login_shell_var(&shell, "-ilc", "ZDOTDIR", Duration::from_secs(5)),
            Some("/home/me/.config/zsh".into())
        );
    }

    /// fish rejects `${NAME}`, "Variables cannot be bracketed", and exits 127.
    #[test]
    fn the_command_is_valid_fish() {
        let root = tempfile::tempdir().unwrap();
        let shell = install_script(
            root.path(),
            "fake-fish",
            "#!/bin/sh\ncase \"$2\" in *'${'*) exit 127 ;; esac\nZDOTDIR=/z\nexport ZDOTDIR\neval \"$2\"\n",
        );

        assert_eq!(
            login_shell_var(&shell, "-ilc", "ZDOTDIR", Duration::from_secs(5)),
            Some("/z".into())
        );
    }

    #[test]
    fn an_unset_variable_reads_as_none() {
        let root = tempfile::tempdir().unwrap();
        let shell = install_script(root.path(), "fake-shell", "#!/bin/sh\neval \"$2\"\n");

        assert_eq!(
            login_shell_var(
                &shell,
                "-ilc",
                "FADOGEN_UNSET_VARIABLE",
                Duration::from_secs(5)
            ),
            None
        );
    }

    /// A profile that starts a background process keeps stdout open after
    /// the shell exits.
    #[test]
    fn reads_the_answer_while_a_background_process_holds_stdout() {
        let root = tempfile::tempdir().unwrap();
        let shell = install_script(
            root.path(),
            "daemon-shell",
            "#!/bin/sh\nsleep 5 &\nZDOTDIR=/z\nexport ZDOTDIR\neval \"$2\"\n",
        );

        let started = std::time::Instant::now();
        let value = login_shell_var(&shell, "-ilc", "ZDOTDIR", Duration::from_secs(2));

        assert_eq!(value, Some("/z".into()));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// Nothing keeps reading after the answer: a background process writing
    /// later finds the pipe closed instead of pinning a reader thread.
    #[test]
    fn releases_the_pipe_once_answered() {
        let root = tempfile::tempdir().unwrap();
        let closed = root.path().join("closed");
        let shell = install_script(
            root.path(),
            "daemon-shell",
            &format!(
                "#!/bin/sh\n( trap '' PIPE; sleep 1; echo late || touch '{}' ) &\nZDOTDIR=/z\nexport ZDOTDIR\neval \"$2\"\n",
                closed.display()
            ),
        );

        let value = login_shell_var(&shell, "-ilc", "ZDOTDIR", Duration::from_secs(5));
        std::thread::sleep(Duration::from_secs(2));

        assert_eq!(value, Some("/z".into()));
        assert!(closed.exists(), "the late write should have failed");
    }

    #[test]
    fn gives_up_on_a_login_shell_that_does_not_answer_in_time() {
        let root = tempfile::tempdir().unwrap();
        // A profile that blocks on a network call or a prompt waiting for input.
        let shell = install_script(
            root.path(),
            "slow-shell",
            "#!/bin/sh\nsleep 3\neval \"$2\"\n",
        );

        let started = std::time::Instant::now();
        let path = login_shell_var(&shell, "-ilc", "PATH", Duration::from_millis(200));

        assert_eq!(path, None);
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
