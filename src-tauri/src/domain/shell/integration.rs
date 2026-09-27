//! Shell configuration integration.
//!
//! Puts the shims directory, `paths::shims_dir()`, first on the user's PATH:
//! - Unix: a generated POSIX `env` script, sourced from the login shell's
//!   startup files, or a fish `conf.d` snippet
//! - Windows: the user `Path` in the registry

use crate::domain::services::error::ServiceError;
use crate::infra::paths;

type Result<T> = crate::domain::services::error::Result<T>;

// ============================================================================
// UNIX IMPLEMENTATION
// ============================================================================

#[cfg(unix)]
use super::files::{Mode, install_file};
#[cfg(unix)]
use std::ffi::OsString;
#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::Duration;

/// Heads the block that sources the env script in a startup file, worded
/// so that no comment of the user's own matches it.
#[cfg(unix)]
const FADOGEN_MARKER: &str = "# Added by Fadogen: puts its bin directory first on PATH";

/// The shell families whose startup files differ.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shell {
    Bash,
    Zsh,
    Fish,
    /// Any other shell reads `~/.profile` when it reads anything.
    Other,
}

#[cfg(unix)]
impl Shell {
    fn from_path(shell: &Path) -> Self {
        match shell.file_name().and_then(|name| name.to_str()) {
            Some("bash") => Self::Bash,
            Some("zsh") => Self::Zsh,
            Some("fish") => Self::Fish,
            _ => Self::Other,
        }
    }
}

/// Where the shells look for their startup files.
#[cfg(unix)]
struct ShellDirs {
    home: PathBuf,
    /// `$ZDOTDIR` as zsh starts, set by `/etc/zshenv` or exported, where it
    /// looks for `.zshenv` instead of `$HOME`.
    early_zdotdir: Option<PathBuf>,
    /// `$ZDOTDIR` once an interactive login shell has read its startup
    /// files, where zsh reads the others instead of `$HOME`.
    zdotdir: Option<PathBuf>,
    /// `$XDG_CONFIG_HOME`, where fish reads its configuration.
    xdg_config_home: Option<PathBuf>,
}

#[cfg(unix)]
impl ShellDirs {
    /// Reads the directories for `shell`, found at `shell_path`, given the
    /// `home` and the `exported_zdotdir` of the app's environment. A zsh user
    /// usually sets `ZDOTDIR` in `~/.zshenv`, which an app launched from the
    /// desktop never reads, so zsh itself is asked when it is not exported:
    /// `-fc` reads no user file and gives the directory of `.zshenv`, `-ilc`
    /// reads them all and gives the directory of the others.
    fn from_env(
        shell: Shell,
        shell_path: &Path,
        home: PathBuf,
        exported_zdotdir: Option<OsString>,
    ) -> Self {
        let zdotdir = |flags| {
            (shell == Shell::Zsh)
                .then(|| {
                    resolve_zdotdir(exported_zdotdir.clone(), || {
                        super::login_shell_var(
                            shell_path,
                            flags,
                            "ZDOTDIR",
                            Duration::from_secs(10),
                        )
                    })
                })
                .flatten()
        };
        Self {
            early_zdotdir: zdotdir("-fc"),
            zdotdir: zdotdir("-ilc"),
            home,
            // A relative value is invalid and is ignored.
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute()),
        }
    }

    /// The startup files that source the env script for a POSIX-family shell.
    ///
    /// - zsh: `.zshenv`, the only file a shell that is neither a login nor an
    ///   interactive shell reads, `zsh -c` or a script run by cron, then
    ///   `.zprofile`, read by login shells after macOS's `path_helper` has
    ///   moved `/etc/paths` ahead of what `.zshenv` put first, and `.zshrc`,
    ///   read by interactive shells, where the block follows the PATH
    ///   changes of that file
    /// - bash: the one login file bash reads, the first existing of
    ///   `.bash_profile`, `.bash_login` and `.profile`, never a new
    ///   `.bash_profile` that would hide an existing `.profile`, plus
    ///   `.bashrc`, the only file of the terminals that are not login shells
    /// - any other shell: `.profile`
    fn startup_files(&self, shell: Shell) -> Vec<PathBuf> {
        let home = &self.home;
        match shell {
            Shell::Zsh => {
                let early = self.early_zdotdir.as_ref().unwrap_or(home);
                let dir = self.zdotdir.as_ref().unwrap_or(home);
                vec![
                    early.join(".zshenv"),
                    dir.join(".zprofile"),
                    dir.join(".zshrc"),
                ]
            }
            Shell::Bash => {
                let login = [".bash_profile", ".bash_login", ".profile"]
                    .into_iter()
                    .map(|name| home.join(name))
                    .find(|path| path.exists())
                    .unwrap_or_else(|| home.join(".bash_profile"));
                vec![login, home.join(".bashrc")]
            }
            Shell::Fish | Shell::Other => vec![home.join(".profile")],
        }
    }

    /// The fish snippet, which fish sources from its `conf.d` at startup.
    fn fish_conf(&self) -> PathBuf {
        self.xdg_config_home
            .clone()
            .unwrap_or_else(|| self.home.join(".config"))
            .join("fish")
            .join("conf.d")
            .join("fadogen.fish")
    }
}

/// Quotes `value` as one POSIX shell word.
#[cfg(unix)]
fn sh_quote(value: &Path) -> String {
    format!("'{}'", value.display().to_string().replace('\'', r"'\''"))
}

/// Quotes `value` as one fish word.
#[cfg(unix)]
fn fish_quote(value: &Path) -> String {
    let escaped = value
        .display()
        .to_string()
        .replace('\\', r"\\")
        .replace('\'', r"\'");
    format!("'{escaped}'")
}

/// A POSIX script that puts `shims_dir` first on PATH. A PATH that already
/// starts with it is left alone, so nested shells do not stack copies; a
/// PATH holding it further down, as `path_helper` leaves it in a nested
/// login shell, gets it back in front.
#[cfg(unix)]
fn posix_env_script(shims_dir: &Path) -> String {
    let dir = sh_quote(shims_dir);
    format!(
        "# Generated by Fadogen: puts its bin directory first on PATH.\n\
         case \"${{PATH}}\" in\n    \
             {dir}|{dir}:*) ;;\n    \
             *) export PATH={dir}\"${{PATH:+:${{PATH}}}}\" ;;\n\
         esac\n"
    )
}

/// The fish snippet: `fish_add_path` moves the directory to the front
/// without duplicating it, for this session only.
#[cfg(unix)]
fn fish_script(shims_dir: &Path) -> String {
    format!(
        "# Generated by Fadogen: puts its bin directory first on PATH.\n\
         fish_add_path --global --move --path {}\n",
        fish_quote(shims_dir)
    )
}

/// The startup file line that sources `env_script`. It stays silent and
/// succeeds once the app data is gone, by `make reset` or by hand, rather
/// than failing every new shell.
#[cfg(unix)]
fn source_line(env_script: &Path) -> String {
    let script = sh_quote(env_script);
    format!("if [ -r {script} ]; then . {script}; fi")
}

/// `content` ending with the Fadogen block sourcing `line`, or `None` when it
/// already does. The block goes last so that no PATH change of the file,
/// `brew shellenv` for one, lands ahead of the shim; one found elsewhere,
/// or naming the script of another build of the app, is moved or replaced.
#[cfg(unix)]
fn with_source_line(content: &str, line: &str) -> Option<String> {
    let mut lines = content.lines().peekable();
    let mut kept = Vec::new();
    while let Some(current) = lines.next() {
        if current == FADOGEN_MARKER {
            lines.next();
            continue;
        }
        kept.push(current);
    }

    let mut output = kept.join("\n").trim_end().to_string();
    if !output.is_empty() {
        output.push_str("\n\n");
    }
    output.push_str(&format!("{FADOGEN_MARKER}\n{line}\n"));
    (output.trim_end() != content.trim_end()).then_some(output)
}

/// A zsh startup directory: the exported `ZDOTDIR`, else the one `ask`
/// reads from zsh. Only an absolute path is valid.
#[cfg(unix)]
fn resolve_zdotdir(
    exported: Option<OsString>,
    ask: impl FnOnce() -> Option<OsString>,
) -> Option<PathBuf> {
    exported
        .filter(|value| !value.is_empty())
        .or_else(ask)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// Adds the Fadogen block to the startup file `rc`, after backing it up.
/// A symlinked file belongs to a dotfile manager, or to a read-only store
/// under home-manager, and is left alone, as is a file that cannot be read
/// or written; each is skipped so the other startup files are still
/// configured.
#[cfg(unix)]
fn add_source_line(rc: &Path, line: &str) -> Result<()> {
    let leave_alone = |reason: &str| {
        log::warn!(
            "[Shell] {} {reason}, add this line to it yourself: {line}",
            rc.display()
        );
        Ok(())
    };
    if rc.is_symlink() {
        return leave_alone("is a symlink");
    }
    let existing = match std::fs::read_to_string(rc) {
        Ok(content) => Some(content),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return leave_alone(&format!("cannot be read: {e}")),
    };
    let Some(updated) = with_source_line(existing.as_deref().unwrap_or_default(), line) else {
        return Ok(());
    };

    if existing.is_some() {
        create_backup(rc)?;
    }
    let written = rc
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(rc, updated));
    if let Err(e) = written {
        return leave_alone(&format!("cannot be written: {e}"));
    }
    log::info!("[Shell] Enabled integration in {}", rc.display());
    Ok(())
}

#[cfg(unix)]
fn create_backup(config_path: &Path) -> Result<()> {
    let backup_dir = paths::shell_backups_dir()?;
    std::fs::create_dir_all(&backup_dir)?;

    let timestamp = chrono::Utc::now().format("%Y%m%d_%H%M%S");
    let file_name = config_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let backup_path = backup_dir.join(format!("{}.fadogen-backup-{}", file_name, timestamp));

    std::fs::copy(config_path, &backup_path)?;
    log::info!("[Shell] Created backup: {}", backup_path.display());

    Ok(())
}

/// Writes the fish snippet at `conf`.
#[cfg(unix)]
fn install_fish_snippet(conf: &Path) -> Result<()> {
    install_file(
        conf,
        fish_script(&paths::shims_dir()?).as_bytes(),
        Mode::Regular,
    )?;
    Ok(())
}

/// Writes the env script and returns its path.
#[cfg(unix)]
fn install_env_script() -> Result<PathBuf> {
    let env_script = paths::shell_env_script()?;
    install_file(
        &env_script,
        posix_env_script(&paths::shims_dir()?).as_bytes(),
        Mode::Regular,
    )?;
    Ok(env_script)
}

#[cfg(unix)]
fn enable_shell_integration_unix() -> Result<()> {
    let shell_path = super::login_shell();
    let shell = Shell::from_path(&shell_path);
    let home = dirs::home_dir()
        .ok_or_else(|| ServiceError::Shell("Cannot determine home directory".into()))?;
    let dirs = ShellDirs::from_env(shell, &shell_path, home, std::env::var_os("ZDOTDIR"));
    install_for(shell, &dirs)
}

/// Configures `shell` to put the shims directory first on PATH, through the
/// startup files `dirs` locates.
#[cfg(unix)]
fn install_for(shell: Shell, dirs: &ShellDirs) -> Result<()> {
    if shell == Shell::Fish {
        return install_fish_snippet(&dirs.fish_conf());
    }

    let line = source_line(&install_env_script()?);
    for rc in dirs.startup_files(shell) {
        add_source_line(&rc, &line)?;
    }
    Ok(())
}

// ============================================================================
// WINDOWS IMPLEMENTATION
// ============================================================================

/// `path` with `entry` first and listed once, or `None` when it already
/// starts with it. Entries compare as Windows does: case-insensitively,
/// trailing `\` ignored.
#[cfg(any(windows, test))]
fn prepend_path_entry(path: &str, entry: &str) -> Option<String> {
    let normalize = |p: &str| p.trim().trim_end_matches('\\').to_lowercase();
    let wanted = normalize(entry);
    if path
        .split(';')
        .next()
        .is_some_and(|first| normalize(first) == wanted)
    {
        return None;
    }
    let rest = path
        .split(';')
        .filter(|p| normalize(p) != wanted)
        .collect::<Vec<_>>()
        .join(";");
    Some(if rest.is_empty() {
        entry.to_string()
    } else {
        format!("{entry};{rest}")
    })
}

/// Prepends the shims directory to the user `Path`. The value is written back
/// as `REG_EXPAND_SZ`, the type that keeps its `%USERPROFILE%`-style entries
/// expanding, and is left untouched when it cannot be read as a string.
#[cfg(windows)]
fn enable_shell_integration_windows() -> Result<()> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_EXPAND_SZ, REG_SZ};
    use winreg::types::{FromRegValue, ToRegValue};

    let shims_dir = paths::shims_dir()?;
    let shims_str = shims_dir.to_string_lossy();

    let env = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags("Environment", KEY_READ | KEY_WRITE)
        .map_err(|e| ServiceError::Shell(format!("Failed to open registry: {}", e)))?;

    let current = match env.get_raw_value("Path") {
        Ok(value) if matches!(value.vtype, REG_SZ | REG_EXPAND_SZ) => {
            String::from_reg_value(&value)?
        }
        Ok(value) => {
            log::warn!(
                "[Shell] The user Path is a {:?}, not a string; leaving it unchanged",
                value.vtype
            );
            return Ok(());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(ServiceError::Shell(format!(
                "Failed to read the user Path: {e}"
            )));
        }
    };

    let Some(new_path) = prepend_path_entry(&current, &shims_str) else {
        return Ok(());
    };
    let mut value = new_path.to_reg_value();
    value.vtype = REG_EXPAND_SZ;
    env.set_raw_value("Path", &value)
        .map_err(|e| ServiceError::Shell(format!("Failed to set PATH: {}", e)))?;

    broadcast_environment_change();
    log::info!("[Shell] Added Fadogen to Windows PATH");

    Ok(())
}

#[cfg(windows)]
fn broadcast_environment_change() {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            "Environment\0"
                .encode_utf16()
                .collect::<Vec<u16>>()
                .as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            5000,
            std::ptr::null_mut(),
        );
    }
}

// ============================================================================
// PUBLIC API
// ============================================================================

pub(crate) fn enable_shell_integration() -> Result<()> {
    #[cfg(unix)]
    return enable_shell_integration_unix();

    #[cfg(windows)]
    return enable_shell_integration_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepends_a_missing_entry() {
        assert_eq!(
            prepend_path_entry(r"C:\Windows;%USERPROFILE%\bin", r"C:\Fadogen\bin").as_deref(),
            Some(r"C:\Fadogen\bin;C:\Windows;%USERPROFILE%\bin")
        );
    }

    #[test]
    fn an_empty_path_becomes_the_entry() {
        assert_eq!(
            prepend_path_entry("", r"C:\Fadogen\bin").as_deref(),
            Some(r"C:\Fadogen\bin")
        );
    }

    #[test]
    fn a_first_entry_is_matched_as_windows_does() {
        let path = r"c:\fadogen\BIN\;C:\Windows;C:\Git\bin";
        assert_eq!(prepend_path_entry(path, r"C:\Fadogen\bin"), None);
    }

    /// Behind another PHP, a listed entry would lose to it.
    #[test]
    fn a_listed_entry_further_down_moves_to_the_front() {
        let path = r"C:\php;c:\fadogen\BIN\;C:\Git\bin";
        assert_eq!(
            prepend_path_entry(path, r"C:\Fadogen\bin").as_deref(),
            Some(r"C:\Fadogen\bin;C:\php;C:\Git\bin")
        );
    }

    #[cfg(unix)]
    mod unix_tests {
        use super::super::*;
        use std::process::Command;
        use tempfile::TempDir;

        const LINE: &str = "if [ -r '/app/shell/env' ]; then . '/app/shell/env'; fi";
        const BLOCK: &str = "# Added by Fadogen: puts its bin directory first on PATH\n\
             if [ -r '/app/shell/env' ]; then . '/app/shell/env'; fi\n";

        fn dirs(home: &Path) -> ShellDirs {
            ShellDirs {
                home: home.to_path_buf(),
                early_zdotdir: None,
                zdotdir: None,
                xdg_config_home: None,
            }
        }

        /// Sources the env script for `bin` under `path` and returns the PATH.
        fn path_after_sourcing(bin: &Path, path: &str) -> String {
            let temp = TempDir::new().unwrap();
            let script = temp.path().join("env");
            std::fs::write(&script, posix_env_script(bin)).unwrap();
            let output = Command::new("/bin/sh")
                .arg("-c")
                .arg(r#". "$1" && printf '%s' "$PATH""#)
                .arg("sh")
                .arg(&script)
                .env("PATH", path)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            String::from_utf8(output.stdout).unwrap()
        }

        #[test]
        fn detects_the_shell_from_its_path() {
            assert_eq!(Shell::from_path(Path::new("/bin/bash")), Shell::Bash);
            assert_eq!(
                Shell::from_path(Path::new("/opt/homebrew/bin/zsh")),
                Shell::Zsh
            );
            assert_eq!(
                Shell::from_path(Path::new("/usr/local/bin/fish")),
                Shell::Fish
            );
            assert_eq!(Shell::from_path(Path::new("/bin/dash")), Shell::Other);
            assert_eq!(Shell::from_path(Path::new("/bin/bashful")), Shell::Other);
        }

        #[test]
        fn the_env_script_prepends_the_bin_directory() {
            let bin = Path::new("/Users/me/Library/Application Support/app/bin");
            assert_eq!(
                path_after_sourcing(bin, "/usr/bin:/bin"),
                format!("{}:/usr/bin:/bin", bin.display())
            );
        }

        #[test]
        fn the_env_script_keeps_a_path_that_starts_with_it() {
            let bin = Path::new("/app/bin");
            assert_eq!(
                path_after_sourcing(bin, "/app/bin:/usr/bin"),
                "/app/bin:/usr/bin"
            );
        }

        /// A nested login shell on macOS, after `path_helper` moved it back.
        #[test]
        fn the_env_script_moves_it_back_in_front() {
            let bin = Path::new("/app/bin");
            assert_eq!(
                path_after_sourcing(bin, "/usr/local/bin:/app/bin"),
                "/app/bin:/usr/local/bin:/app/bin"
            );
        }

        #[test]
        fn the_env_script_handles_an_empty_path_and_quotes() {
            let bin = Path::new("/it's here/bin");
            assert_eq!(path_after_sourcing(bin, ""), "/it's here/bin");
        }

        #[test]
        fn the_fish_snippet_moves_the_directory_to_the_front() {
            let script = fish_script(Path::new("/it's/bin"));
            assert!(script.contains(r"fish_add_path --global --move --path '/it\'s/bin'"));
        }

        #[test]
        fn zsh_sources_it_from_zshenv_zprofile_and_zshrc() {
            let home = Path::new("/home/me");
            assert_eq!(
                dirs(home).startup_files(Shell::Zsh),
                vec![
                    home.join(".zshenv"),
                    home.join(".zprofile"),
                    home.join(".zshrc")
                ]
            );
        }

        /// zsh has already looked for `.zshenv` in `$HOME` when `~/.zshenv`
        /// sets `ZDOTDIR`.
        #[test]
        fn a_zdotdir_set_by_zshenv_leaves_zshenv_in_home() {
            let home = Path::new("/home/me");
            let zdotdir = home.join(".config/zsh");
            let dirs = ShellDirs {
                zdotdir: Some(zdotdir.clone()),
                ..dirs(home)
            };
            assert_eq!(
                dirs.startup_files(Shell::Zsh),
                vec![
                    home.join(".zshenv"),
                    zdotdir.join(".zprofile"),
                    zdotdir.join(".zshrc")
                ]
            );
        }

        /// An exported `ZDOTDIR` is known from the start, and no shell is run.
        #[test]
        fn an_exported_zdotdir_holds_all_three_files() {
            let zdotdir = Path::new("/xdg/zsh");
            let dirs = ShellDirs::from_env(
                Shell::Zsh,
                Path::new("/nonexistent/zsh"),
                PathBuf::from("/home/me"),
                Some(zdotdir.into()),
            );
            assert_eq!(
                dirs.startup_files(Shell::Zsh),
                vec![
                    zdotdir.join(".zshenv"),
                    zdotdir.join(".zprofile"),
                    zdotdir.join(".zshrc")
                ]
            );
        }

        /// Debian and Ubuntu ship `.profile` and `.bashrc` only.
        #[test]
        fn bash_never_hides_an_existing_profile() {
            let temp = TempDir::new().unwrap();
            let home = temp.path();
            std::fs::write(home.join(".profile"), "").unwrap();
            std::fs::write(home.join(".bashrc"), "").unwrap();

            assert_eq!(
                dirs(home).startup_files(Shell::Bash),
                vec![home.join(".profile"), home.join(".bashrc")]
            );
        }

        #[test]
        fn bash_prefers_the_login_file_bash_reads_first() {
            let temp = TempDir::new().unwrap();
            let home = temp.path();
            std::fs::write(home.join(".bash_login"), "").unwrap();
            std::fs::write(home.join(".profile"), "").unwrap();

            assert_eq!(
                dirs(home).startup_files(Shell::Bash),
                vec![home.join(".bash_login"), home.join(".bashrc")]
            );
        }

        #[test]
        fn bash_creates_bash_profile_when_no_login_file_exists() {
            let temp = TempDir::new().unwrap();
            let home = temp.path();
            assert_eq!(
                dirs(home).startup_files(Shell::Bash),
                vec![home.join(".bash_profile"), home.join(".bashrc")]
            );
        }

        #[test]
        fn other_shells_read_profile() {
            let temp = TempDir::new().unwrap();
            let home = temp.path();
            assert_eq!(
                dirs(home).startup_files(Shell::Other),
                vec![home.join(".profile")]
            );
        }

        #[test]
        fn the_fish_snippet_follows_xdg_config_home() {
            let home = Path::new("/home/me");
            assert_eq!(
                dirs(home).fish_conf(),
                home.join(".config/fish/conf.d/fadogen.fish")
            );
            let dirs = ShellDirs {
                xdg_config_home: Some(PathBuf::from("/xdg")),
                ..dirs(home)
            };
            assert_eq!(dirs.fish_conf(), Path::new("/xdg/fish/conf.d/fadogen.fish"));
        }

        #[test]
        fn appends_the_block_after_the_user_content() {
            assert_eq!(
                with_source_line("export FOO=bar\n", LINE),
                Some(format!("export FOO=bar\n\n{BLOCK}"))
            );
            assert_eq!(with_source_line("", LINE), Some(BLOCK.to_string()));
        }

        #[test]
        fn a_final_block_needs_no_write() {
            let content = format!("export FOO=bar\n\n{BLOCK}\n");
            assert_eq!(with_source_line(&content, LINE), None);
        }

        /// A PATH change added below the block, `brew shellenv` for one,
        /// would put another PHP ahead of the shim.
        #[test]
        fn moves_the_block_back_to_the_end() {
            let content = format!("{BLOCK}eval \"$(brew shellenv)\"\n");
            assert_eq!(
                with_source_line(&content, LINE),
                Some(format!("eval \"$(brew shellenv)\"\n\n{BLOCK}"))
            );
        }

        #[test]
        fn the_source_line_is_guarded() {
            assert_eq!(source_line(Path::new("/app/shell/env")), LINE);
        }

        /// Runs the source line of `script` in sh, then prints the PATH.
        fn source_in_sh(script: &Path) -> std::process::Output {
            Command::new("/bin/sh")
                .arg("-c")
                .arg(format!("{}\nprintf '%s' \"$PATH\"", source_line(script)))
                .env("PATH", "/usr/bin")
                .output()
                .unwrap()
        }

        /// App data removed, by `make reset` or by hand, leaves the block behind.
        #[test]
        fn a_missing_env_script_is_skipped_silently() {
            let temp = TempDir::new().unwrap();
            let output = source_in_sh(&temp.path().join("shell/env"));
            assert!(output.status.success());
            assert!(output.stderr.is_empty());
            assert_eq!(output.stdout, b"/usr/bin");
        }

        #[test]
        fn a_present_env_script_is_sourced() {
            let temp = TempDir::new().unwrap();
            let script = temp.path().join("it's here").join("env");
            std::fs::create_dir_all(script.parent().unwrap()).unwrap();
            std::fs::write(&script, posix_env_script(Path::new("/app/bin"))).unwrap();
            assert_eq!(source_in_sh(&script).stdout, b"/app/bin:/usr/bin");
        }

        /// The app data root the tests that write into it share.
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

        /// The storage beside it holds `caddy` and `cloudflared`, which
        /// would shadow the user's own.
        #[test]
        fn the_env_script_puts_only_the_shims_directory_on_path() {
            let shims = shims();

            let output = source_in_sh(&install_env_script().unwrap());

            let expected = format!("{}:/usr/bin", shims.display());
            assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
        }

        #[test]
        fn the_fish_snippet_names_the_shims_directory() {
            let shims = shims();
            let temp = TempDir::new().unwrap();
            let conf = temp.path().join("fadogen.fish");

            install_fish_snippet(&conf).unwrap();

            assert_eq!(std::fs::read_to_string(conf).unwrap(), fish_script(&shims));
        }

        /// The PATH launchd and cron give their jobs, trimmed to what zsh
        /// needs.
        const BARE_PATH: &str = "/usr/bin:/bin";

        /// A stand-in for the user's zsh that runs it from `home` under a
        /// bare environment, as the app runs the user's zsh from its own.
        fn zsh_in(home: &Path) -> (TempDir, PathBuf) {
            use std::os::unix::fs::PermissionsExt;
            let root = TempDir::new().unwrap();
            let shell = root.path().join("zsh");
            std::fs::write(
                &shell,
                format!(
                    "#!/bin/sh\nexec env -i HOME={} PATH={BARE_PATH} zsh \"$@\"\n",
                    sh_quote(home)
                ),
            )
            .unwrap();
            std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
            (root, shell)
        }

        /// Writes the startup files of the zsh found by `zsh_in(home)` as
        /// the app does.
        fn install_for_zsh(home: &Path) {
            let (_root, shell) = zsh_in(home);
            let dirs = ShellDirs::from_env(Shell::Zsh, &shell, home.to_path_buf(), None);
            install_for(Shell::Zsh, &dirs).unwrap();
        }

        /// The first PATH entry `program` prints when run by `args` from
        /// `home` under a bare environment.
        fn first_path_entry(home: &Path, program: &str, args: &[&str]) -> String {
            let output = Command::new(program)
                .args(args)
                .env_clear()
                .env("HOME", home)
                .env("PATH", BARE_PATH)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
            let path = String::from_utf8(output.stdout).unwrap();
            path.split(':').next().unwrap().to_string()
        }

        const PRINT_PATH: &str = r#"printf '%s' "$PATH""#;

        /// A terminal opens a login or an interactive shell; `zsh -c`, a
        /// script run by cron or launchd, and `ssh host command` are
        /// neither, and cron runs its jobs under `/bin/sh`, which has
        /// already counted a shell level.
        #[test]
        fn every_zsh_puts_the_shims_directory_first() {
            let shims = shims();
            let home = TempDir::new().unwrap();
            install_for_zsh(home.path());

            for flags in [
                &["-l", "-i", "-c"][..],
                &["-l", "-c"],
                &["-i", "-c"],
                &["-c"],
            ] {
                let args = [flags, &[PRINT_PATH]].concat();
                assert_eq!(
                    first_path_entry(home.path(), "zsh", &args),
                    shims.display().to_string(),
                    "zsh {flags:?}"
                );
            }
            let nested = format!("zsh -c '{PRINT_PATH}'");
            assert_eq!(
                first_path_entry(home.path(), "bash", &["-c", &nested]),
                shims.display().to_string(),
                "bash -c 'zsh -c'"
            );
        }

        /// zsh looks for `.zshenv` before reading it: a `ZDOTDIR` set there
        /// only moves the files read after it.
        #[test]
        fn a_zdotdir_set_by_zshenv_moves_only_the_later_files() {
            let shims = shims();
            let home = TempDir::new().unwrap();
            let home = home.path();
            let zdotdir = home.join(".config/zsh");
            std::fs::write(
                home.join(".zshenv"),
                "export ZDOTDIR=\"$HOME/.config/zsh\"\n",
            )
            .unwrap();

            install_for_zsh(home);

            for rc in [
                home.join(".zshenv"),
                zdotdir.join(".zprofile"),
                zdotdir.join(".zshrc"),
            ] {
                let content = std::fs::read_to_string(&rc).unwrap();
                assert!(content.contains(FADOGEN_MARKER), "{}", rc.display());
            }
            assert!(!zdotdir.join(".zshenv").exists());
            assert!(!home.join(".zprofile").exists());
            assert!(!home.join(".zshrc").exists());
            for flags in [&["-l", "-i", "-c"][..], &["-c"]] {
                let args = [flags, &[PRINT_PATH]].concat();
                assert_eq!(
                    first_path_entry(home, "zsh", &args),
                    shims.display().to_string(),
                    "zsh {flags:?}"
                );
            }
        }

        #[test]
        fn replaces_the_block_of_another_build() {
            let content = format!("{}alias ll='ls -l'\n", BLOCK.replace("/app/", "/dev/"));
            assert_eq!(
                with_source_line(&content, LINE),
                Some(format!("alias ll='ls -l'\n\n{BLOCK}"))
            );
        }

        /// A `# Fadogen` comment of the user's own is not the generated block.
        #[test]
        fn keeps_a_user_comment_that_names_fadogen() {
            let content = "# Fadogen\n. ~/fadogen-tools.sh\n";
            assert_eq!(
                with_source_line(content, LINE),
                Some(format!("{content}\n{BLOCK}"))
            );
        }

        #[test]
        fn zdotdir_comes_from_the_login_shell_when_not_exported() {
            assert_eq!(
                resolve_zdotdir(None, || Some("/home/me/.config/zsh".into())),
                Some(PathBuf::from("/home/me/.config/zsh"))
            );
            assert_eq!(
                resolve_zdotdir(Some("/xdg/zsh".into()), || panic!("no shell needed")),
                Some(PathBuf::from("/xdg/zsh"))
            );
            assert_eq!(resolve_zdotdir(None, || Some("relative".into())), None);
        }

        #[test]
        fn leaves_a_symlinked_startup_file_alone() {
            let temp = TempDir::new().unwrap();
            let target = temp.path().join("dotfiles-zshrc");
            let rc = temp.path().join(".zshrc");
            std::fs::write(&target, "managed\n").unwrap();
            std::os::unix::fs::symlink(&target, &rc).unwrap();

            add_source_line(&rc, LINE).unwrap();

            assert_eq!(std::fs::read_to_string(&target).unwrap(), "managed\n");
        }

        #[test]
        /// Skipped rather than failed, so the next startup file, `.zshrc`
        /// after `.zprofile`, is still configured.
        fn an_unreadable_startup_file_is_skipped_untouched() {
            let temp = TempDir::new().unwrap();
            let rc = temp.path().join(".profile");
            std::fs::write(&rc, b"caf\xe9\n").unwrap();

            assert!(add_source_line(&rc, LINE).is_ok());
            assert_eq!(std::fs::read(&rc).unwrap(), b"caf\xe9\n");
        }

        /// The backup taken before the write lands in the app data.
        #[test]
        fn a_read_only_startup_file_is_skipped_untouched() {
            use std::os::unix::fs::PermissionsExt;
            app_data();
            let temp = TempDir::new().unwrap();
            let rc = temp.path().join(".zprofile");
            std::fs::write(&rc, "export FOO=bar\n").unwrap();
            std::fs::set_permissions(&rc, std::fs::Permissions::from_mode(0o444)).unwrap();

            assert!(add_source_line(&rc, LINE).is_ok());
            assert_eq!(std::fs::read_to_string(&rc).unwrap(), "export FOO=bar\n");
        }

        #[test]
        fn creates_a_missing_startup_file() {
            let temp = TempDir::new().unwrap();
            let rc = temp.path().join(".zprofile");

            add_source_line(&rc, LINE).unwrap();

            assert_eq!(std::fs::read_to_string(&rc).unwrap(), BLOCK);
        }
    }
}
