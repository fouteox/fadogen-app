use super::*;
use std::process::Command;
use tempfile::TempDir;

const LINE: &str = "if [ -r '/app/shell/env' ]; then . '/app/shell/env'; fi";
const BLOCK: &str = "# Added by Fadogen: puts its bin directory first on PATH\n\
             if [ -r '/app/shell/env' ]; then . '/app/shell/env'; fi\n";

/// Whether read-only permissions refuse this process a write. Root
/// writes through them, as in a Claude Code cloud session, where the
/// tests that need a refusal skip that part and say so.
fn permissions_refuse_writes() -> bool {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
    let refused = std::fs::write(dir.path().join("probe"), b"").is_err();
    if !refused {
        eprintln!("skipped: this process writes through read-only permissions");
    }
    refused
}

fn dirs(home: &Path) -> ShellDirs {
    ShellDirs {
        home: home.to_path_buf(),
        early_zdotdir: None,
        zdotdir: None,
        xdg_config_home: None,
        nu_autoload: None,
    }
}

/// Installs an executable `name` in `dir` that runs `body`.
fn install_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    crate::shared::test_exec::write_executable(&path, body, 0o755);
    path
}

/// The app data root the tests that write into it share. Every test
/// whose code reaches `paths::shims_dir()` calls it first: tests run
/// in any order, and alone under `--exact`.
fn app_data() -> &'static PathBuf {
    if paths::app_data_dir().is_err() {
        paths::init_test_app_data_dir(TempDir::new().unwrap().keep());
    }
    paths::app_data_dir().unwrap()
}

/// The shims directory under `app_data()`.
fn shims() -> PathBuf {
    app_data().join("shell").join("bin")
}

/// A stand-in for `nu -c` that knows the one command the app asks:
/// it prints the last vendor autoload directory, `dir`, where nu
/// would, after running `before`.
fn nu_answering(dir: &Path, before: &str) -> (TempDir, PathBuf) {
    let root = TempDir::new().unwrap();
    let nu = install_script(
        root.path(),
        "nu",
        &format!(
            "#!/bin/sh\n{before}\n[ \"$1\" = -c ] || exit 2\n\
                     printf '%s\\n' \"$2\" | sed -n 's#^print \\$\"\\(.*\\)(\\$nu\\.vendor-autoload-dirs | last)\\(.*\\)\"$#\\1{}\\2#p'\n",
            dir.display()
        ),
    );
    (root, nu)
}

/// The PATH launchd and cron give their jobs, trimmed to what zsh
/// needs.
const BARE_PATH: &str = "/usr/bin:/bin";

/// A stand-in for the user's zsh that runs it from `home` under a
/// bare environment, as the app runs the user's zsh from its own.
fn zsh_in(home: &Path) -> (TempDir, PathBuf) {
    let root = TempDir::new().unwrap();
    let shell = install_script(
        root.path(),
        "zsh",
        &format!(
            "#!/bin/sh\nexec env -i HOME={} PATH={BARE_PATH} zsh \"$@\"\n",
            sh_quote(home)
        ),
    );
    (root, shell)
}

mod directories;
mod discovery;
mod installed;
mod nushell;
mod scripts;
mod startup;
mod warnings;
mod zsh;
