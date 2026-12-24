//! Fadogen Shim - Version-aware PHP router and managed Go launcher.
//!
//! This binary is installed as `php` in `<app_data>/shell/bin`, the directory
//! put on PATH, and runs the PHP the current directory asks for: the PHP
//! member of its pod for a project in Container mode, else the PHP CLI of
//! the version it pins, from the app's storage, `<app_data>/bin`.
//!
//! Flow:
//! 1. Unless `FADOGEN_PHP=host` asks for the host's PHP, look the CWD up in
//!    the index of the projects, `<app_data>/shell/projects`: inside one in
//!    Container mode, run `php`, or `composer` when the run is the
//!    composer wrapper beside the shim, in its PHP member through
//!    `podman exec`, once the member is seen running
//! 2. Otherwise take the version `FADOGEN_PHP_VERSION` names, else search for
//!    a `.tool-versions` file from the CWD upward and read its
//!    `php <version>` line, else read `php.default` in the storage
//! 3. Give PHP the configuration environment of that version, the one the
//!    app gives it: `PHP_INI_SCAN_DIR`, and `PHPRC` under Windows
//! 4. Hand over to `<bin>/php<short>/php-cli`, or to `podman`, with all
//!    arguments forwarded: `exec` on Unix, so signals and the exit status
//!    belong to the program itself; spawn and wait on Windows, which has no
//!    `exec`

use std::env;
use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio, exit};

use fadogen_shim::php_ini;
use fadogen_shim::projects::{self, Index, PodRun};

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
    let args: Vec<OsString> = env::args_os().skip(1).collect();

    if env::current_exe().is_ok_and(|shim| shim.file_stem().is_some_and(|name| name == "go")) {
        let binary = bin_dir.join("go/bin").join(format!("go{EXE_EXT}"));
        let mut cmd = Command::new(&binary);
        cmd.args(args);
        let error = hand_over(cmd);
        eprintln!(
            "fadogen-shim: failed to execute {}: {error}",
            binary.display()
        );
        exit(1);
    }

    if env::var_os(projects::HOST_OVERRIDE.0)
        .is_some_and(|value| value == projects::HOST_OVERRIDE.1)
    {
        debug!(
            "{}={}: the host's PHP",
            projects::HOST_OVERRIDE.0,
            projects::HOST_OVERRIDE.1
        );
    } else if let Some(index) = read_index()
        && let Ok(cwd) = env::current_dir()
        && let Some(run) = index.route(&cwd, pins_php)
    {
        run_in_pod(&index, &run, &bin_dir, &args);
    }

    let Some(version) = env::var(projects::VERSION_OVERRIDE)
        .ok()
        .filter(|version| !version.is_empty())
        .or_else(|| find_tool_version("php"))
        .or_else(|| find_default_version(&bin_dir))
    else {
        eprintln!("fadogen-shim: no PHP version specified. Use .tool-versions or set a default.");
        exit(1);
    };
    debug!("resolved version={version}");

    let real_binary = resolve_binary_path(&bin_dir, &version);
    debug!("executing {}", real_binary.display());

    let mut cmd = Command::new(&real_binary);
    cmd.args(&args);

    let config_dir = resolve_php_config_dir(&bin_dir, &version);
    if config_dir.exists() {
        for (key, value) in php_ini::env(&config_dir) {
            cmd.env(key, value);
        }
    }

    let error = hand_over(cmd);
    eprintln!(
        "fadogen-shim: failed to execute {}: {}",
        real_binary.display(),
        error
    );
    exit(1);
}

/// The index of the projects, beside the directory the shim runs from.
/// `None` when there is none, or none this shim can read: every run then
/// stays on the host, as before the app first wrote it.
fn read_index() -> Option<Index> {
    let shell_dir = env::current_exe().ok()?.parent()?.parent()?.to_path_buf();
    let path = shell_dir.join(projects::INDEX_FILE);
    let bytes = std::fs::read(&path).ok()?;
    let index = Index::parse(&bytes);
    if index.is_none() {
        debug!("{} is not an index this shim reads", path.display());
    }
    index
}

/// Whether `dir` holds a `.tool-versions` that pins PHP.
fn pins_php(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(".tool-versions"))
        .is_ok_and(|content| parse_tool_versions(&content, "php").is_some())
}

/// Runs the arguments in the PHP member of `run`, never returning: `php`
/// with them, or `composer` with the rest when the first names the
/// composer wrapper, which only the host can read. The member is checked
/// first, so a stopped pod gets a message that says what to do rather
/// than the Engine's own refusal.
fn run_in_pod(index: &Index, run: &PodRun<'_>, bin_dir: &Path, args: &[OsString]) -> ! {
    let connection = index.connection.as_deref();
    let container = run.container;
    let root = run.root.display();
    debug!(
        "{root} runs in Container mode: {container}, in {}",
        run.workdir
    );

    let probe = Command::new("podman")
        .args(projects::running_args(connection, container))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match probe {
        Ok(output) if output.status.success() && output.stdout.trim_ascii() == b"true" => {}
        Ok(_) => {
            eprintln!(
                "fadogen-shim: {root} runs in Container mode, and its PHP member {container} \
                 is not running. Switch the project on in Fadogen, or set {}={} to run the \
                 PHP of this computer instead.",
                projects::HOST_OVERRIDE.0,
                projects::HOST_OVERRIDE.1
            );
            exit(1);
        }
        Err(error) => {
            eprintln!(
                "fadogen-shim: {root} runs in Container mode, and podman could not be run: \
                 {error}"
            );
            exit(1);
        }
    }

    let (program, rest) = match args.split_first() {
        Some((first, rest)) if is_composer_wrapper(first, bin_dir) => ("composer", rest),
        _ => ("php", args),
    };
    let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let mut cmd = Command::new("podman");
    cmd.args(projects::exec_args(connection, run, tty, program, rest));
    let error = hand_over(cmd);
    eprintln!("fadogen-shim: failed to execute podman: {error}");
    exit(1);
}

/// Whether `script` is Composer as the app installs it: the wrapper beside
/// the shim, which a Unix shell runs through its `#!` line, or the phar of
/// the storage, which the Windows wrapper hands the shim. Both live on the
/// host alone, so a pod runs the Composer of its image instead.
fn is_composer_wrapper(script: &std::ffi::OsStr, bin_dir: &Path) -> bool {
    let Ok(script) = std::fs::canonicalize(script) else {
        return false;
    };
    let wrapper = env::current_exe()
        .ok()
        .and_then(|shim| Some(shim.parent()?.join("composer")));
    [wrapper, Some(bin_dir.join("composer.phar"))]
        .into_iter()
        .flatten()
        .filter_map(|candidate| std::fs::canonicalize(candidate).ok())
        .any(|candidate| candidate == script)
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
    // A console handler is local to the shim. The child keeps its own handler.
    if let Err(error) = ctrlc::set_handler(|| {}) {
        return std::io::Error::other(error);
    }
    match cmd.status() {
        Ok(status) => exit(status.code().unwrap_or(1)),
        Err(error) => error,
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

/// Resolves the PHP config directory of a version as the app lays it out,
/// `bin_dir` being `<app_data>/bin`: `<app_data>/config/php/<short>` under
/// macOS and Linux, and under Windows the directory of the binaries,
/// `<app_data>/bin/php<short>`, where php.ini is the main file of PHP.
fn resolve_php_config_dir(bin_dir: &Path, version: &str) -> PathBuf {
    let short = version.replace('.', "");
    #[cfg(windows)]
    {
        bin_dir.join(format!("php{short}"))
    }
    #[cfg(not(windows))]
    {
        bin_dir
            .parent()
            .unwrap_or(bin_dir)
            .join("config")
            .join("php")
            .join(short)
    }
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
    fn the_config_directory_is_where_the_app_writes_php_ini() {
        // The app's `paths::php_config_dir`: beside the binaries under
        // Windows, under config/php elsewhere.
        let dir = resolve_php_config_dir(Path::new("/app/bin"), "8.4");
        #[cfg(windows)]
        assert_eq!(dir, Path::new("/app/bin/php84"));
        #[cfg(not(windows))]
        assert_eq!(dir, Path::new("/app/config/php/84"));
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
