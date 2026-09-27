//! Fadogen Shim - Version-aware PHP router.
//!
//! This binary is installed as `php` in `<app_data>/shell/bin`, the directory
//! put on PATH, and runs the PHP CLI of the version the current directory
//! asks for from the app's storage, `<app_data>/bin`.
//!
//! Flow:
//! 1. Search for a `.tool-versions` file from the CWD upward and read its
//!    `php <version>` line, else read `php.default` in the storage
//! 2. Point `PHP_INI_SCAN_DIR` at that version's config directory
//! 3. Hand over to `<bin>/php<short>/php-cli` with all arguments forwarded:
//!    `exec` on Unix, so signals and the exit status belong to PHP itself;
//!    spawn and wait on Windows, which has no `exec`

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, exit};

#[cfg(windows)]
const EXE_EXT: &str = ".exe";
#[cfg(not(windows))]
const EXE_EXT: &str = "";

fn is_debug() -> bool {
    env::var_os("FADOGEN_SHIM_DEBUG").is_some()
}

macro_rules! debug {
    ($($arg:tt)*) => {
        if is_debug() {
            eprintln!("[fadogen-shim] {}", format!($($arg)*));
        }
    };
}

fn main() {
    let bin_dir = detect_bin_dir();
    debug!("bin_dir={}", bin_dir.display());

    let Some(version) = find_tool_version("php").or_else(|| find_default_version(&bin_dir)) else {
        eprintln!("fadogen-shim: no PHP version specified. Use .tool-versions or set a default.");
        exit(1);
    };
    debug!("resolved version={version}");

    let real_binary = resolve_binary_path(&bin_dir, &version);
    debug!("executing {}", real_binary.display());

    let mut cmd = Command::new(&real_binary);
    cmd.args(env::args_os().skip(1));

    let config_dir = resolve_php_config_dir(&bin_dir, &version);
    if config_dir.exists() {
        // Trailing slash required for PHP_INI_SCAN_DIR
        cmd.env("PHP_INI_SCAN_DIR", format!("{}/", config_dir.display()));
    }

    let error = hand_over(cmd);
    eprintln!(
        "fadogen-shim: failed to execute {}: {}",
        real_binary.display(),
        error
    );
    exit(1);
}

/// Replaces this process with `cmd`, returning only when that fails.
#[cfg(unix)]
fn hand_over(mut cmd: Command) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    cmd.exec()
}

/// Runs `cmd` to completion and exits with its code. Ctrl+C reaches every
/// process of the console, so the shim ignores it and lets PHP decide.
#[cfg(windows)]
fn hand_over(mut cmd: Command) -> std::io::Error {
    ignore_console_interrupts();
    match cmd.status() {
        Ok(status) => exit(status.code().unwrap_or(1)),
        Err(error) => error,
    }
}

/// Registers a console control handler that swallows Ctrl+C and Ctrl+Break.
/// A handler, unlike the `NULL` routine, is not inherited by child processes.
#[cfg(windows)]
fn ignore_console_interrupts() {
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    use windows_sys::core::BOOL;

    unsafe extern "system" fn swallow(_ctrl_type: u32) -> BOOL {
        1
    }
    // SAFETY: registers a static handler that touches no state.
    unsafe {
        SetConsoleCtrlHandler(Some(swallow), 1);
    }
}

/// Detects the app's storage from the executable location: the shim runs
/// from `<app_data>/shell/bin`, the storage is `<app_data>/bin`.
fn detect_bin_dir() -> PathBuf {
    env::current_exe()
        .ok()
        .and_then(|shim| Some(shim.parent()?.parent()?.parent()?.join("bin")))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Resolves the PHP config directory for a version.
/// Config is at <app_data>/config/php/<short>/ (bin_dir is <app_data>/bin/).
fn resolve_php_config_dir(bin_dir: &Path, version: &str) -> PathBuf {
    let short = version.replace('.', "");
    bin_dir
        .parent()
        .unwrap_or(bin_dir)
        .join("config")
        .join("php")
        .join(short)
}

/// Searches for .tool-versions file from current directory upward and extracts tool version.
fn find_tool_version(tool: &str) -> Option<String> {
    let mut dir = env::current_dir().ok()?;
    debug!("resolving '{}' from {}", tool, dir.display());
    loop {
        let tool_versions = dir.join(".tool-versions");
        if tool_versions.exists()
            && let Ok(content) = std::fs::read_to_string(&tool_versions)
        {
            if let Some(version) = parse_tool_versions(&content, tool) {
                debug!("found {} {} in {}", tool, version, tool_versions.display());
                return Some(version);
            }
            debug!("no '{}' key in {}", tool, tool_versions.display());
        }
        if !dir.pop() {
            break;
        }
    }
    debug!("no .tool-versions with '{}' found", tool);
    None
}

/// Parses .tool-versions file content to extract version for a tool.
/// Format: `<tool> <version>` per line, such as `php 8.4`.
fn parse_tool_versions(content: &str, tool: &str) -> Option<String> {
    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .find_map(|line| {
            let mut parts = line.split_whitespace();
            match (parts.next(), parts.next()) {
                (Some(name), Some(version)) if name == tool => Some(version.to_string()),
                _ => None,
            }
        })
}

/// Finds the default version by reading the `php.default` marker file.
fn find_default_version(bin_dir: &Path) -> Option<String> {
    let default_marker = bin_dir.join("php.default");
    let result = std::fs::read_to_string(&default_marker)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    match &result {
        Some(v) => debug!("php.default = {}", v),
        None => debug!("php.default not found or empty"),
    }
    result
}

/// Resolves the path to the PHP CLI of a version.
fn resolve_binary_path(bin_dir: &Path, version: &str) -> PathBuf {
    let short = version.replace('.', "");
    bin_dir
        .join(format!("php{short}"))
        .join(format!("php-cli{EXE_EXT}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_tool_versions_basic() {
        let content = r#"
php 8.4
nodejs 22
"#;
        assert_eq!(parse_tool_versions(content, "php"), Some("8.4".to_string()));
        assert_eq!(
            parse_tool_versions(content, "nodejs"),
            Some("22".to_string())
        );
        assert_eq!(parse_tool_versions(content, "ruby"), None);
    }

    #[test]
    fn test_parse_tool_versions_with_comments() {
        let content = r#"
# This is a comment
php 8.3
# Another comment
nodejs 22
"#;
        assert_eq!(parse_tool_versions(content, "php"), Some("8.3".to_string()));
    }

    #[test]
    fn test_parse_tool_versions_tabs_and_spaces() {
        let content = "php	8.4\nnodejs    22";
        assert_eq!(parse_tool_versions(content, "php"), Some("8.4".to_string()));
    }

    #[test]
    fn test_parse_tool_versions_empty_lines() {
        let content = "\n\nphp 8.4\n\n";
        assert_eq!(parse_tool_versions(content, "php"), Some("8.4".to_string()));
    }

    #[test]
    fn test_resolve_binary_path_php() {
        let bin_dir = Path::new("/app/bin");

        let path = resolve_binary_path(bin_dir, "8.4");
        #[cfg(windows)]
        assert_eq!(path, Path::new("/app/bin/php84/php-cli.exe"));
        #[cfg(not(windows))]
        assert_eq!(path, Path::new("/app/bin/php84/php-cli"));
    }
}
