//! Spin Shim - Version-aware tool router.
//!
//! This binary is copied/hardlinked under different names (php, node, etc.)
//! and routes to the correct version based on .tool-versions file in the current
//! directory or its parents.
//!
//! Flow:
//! 1. Detect tool name from argv[0] (e.g., "php", "node")
//! 2. Search for .tool-versions file from CWD upward
//! 3. Parse `<tool> <version>` line for version
//! 4. Execute real binary with all args forwarded

use std::env;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};

#[cfg(windows)]
const EXE_EXT: &str = ".exe";
#[cfg(not(windows))]
const EXE_EXT: &str = "";

fn is_debug() -> bool {
    env::var("SPIN_SHIM_DEBUG").is_ok()
}

macro_rules! debug {
    ($($arg:tt)*) => {
        if is_debug() {
            eprintln!("[spin-shim] {}", format!($($arg)*));
        }
    };
}

fn main() {
    let tool = detect_tool_name();
    let bin_dir = detect_bin_dir();
    debug!("tool={}, bin_dir={}", tool, bin_dir.display());

    let version = find_tool_version(tool_versions_key(&tool))
        .or_else(|| find_default_version(&bin_dir, default_marker_key(&tool)));
    debug!("resolved version={:?}", version);

    if tool == "composer" {
        run_composer(&bin_dir, version.as_deref());
    }

    let real_binary = resolve_binary_path(&bin_dir, &tool, version.as_deref());
    debug!("executing {}", real_binary.display());

    let mut cmd = Command::new(&real_binary);

    // PHP needs PHP_INI_SCAN_DIR to find php.ini
    if tool == "php" {
        if let Some(v) = &version {
            let config_dir = resolve_php_config_dir(&bin_dir, v);
            if config_dir.exists() {
                // Trailing slash required for PHP_INI_SCAN_DIR
                let env_value = format!("{}/", config_dir.display());
                cmd.env("PHP_INI_SCAN_DIR", &env_value);
            }
        }
    }

    let status = cmd
        .args(env::args().skip(1))
        .status()
        .unwrap_or_else(|e| {
            eprintln!(
                "spin-shim: failed to execute {}: {}",
                real_binary.display(),
                e
            );
            exit(1);
        });

    exit(status.code().unwrap_or(1));
}

/// Detects the tool name from the executable path (argv[0]).
fn detect_tool_name() -> String {
    env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_string()))
        .unwrap_or_else(|| "unknown".into())
}

/// Detects the bin directory from the executable location.
fn detect_bin_dir() -> PathBuf {
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Maps binary name to the key used in .tool-versions (asdf format).
fn tool_versions_key(tool: &str) -> &str {
    match tool {
        "node" | "npm" | "npx" => "nodejs",
        "composer" => "php",
        _ => tool,
    }
}

/// Maps binary name to the default marker file key.
fn default_marker_key(tool: &str) -> &str {
    match tool {
        "node" | "npm" | "npx" => "node",
        "composer" => "php",
        _ => tool,
    }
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
        if tool_versions.exists() {
            if let Ok(content) = std::fs::read_to_string(&tool_versions) {
                if let Some(version) = parse_tool_versions(&content, tool) {
                    debug!("found {} {} in {}", tool, version, tool_versions.display());
                    return Some(version);
                }
                debug!("no '{}' key in {}", tool, tool_versions.display());
            }
        }
        if !dir.pop() {
            break;
        }
    }
    debug!("no .tool-versions with '{}' found", tool);
    None
}

/// Parses .tool-versions file content to extract version for a tool.
/// Format: `<tool> <version>` per line (e.g., "php 8.4", "node 22").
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

/// Finds the default version by reading the marker file.
fn find_default_version(bin_dir: &Path, tool: &str) -> Option<String> {
    let default_marker = bin_dir.join(format!("{}.default", tool));
    let result = std::fs::read_to_string(&default_marker)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    match &result {
        Some(v) => debug!("{}.default = {}", tool, v),
        None => debug!("{}.default not found or empty", tool),
    }
    result
}

/// Resolves the path to the real binary for a tool and version.
fn resolve_binary_path(bin_dir: &Path, tool: &str, version: Option<&str>) -> PathBuf {
    match (tool, version) {
        // PHP
        ("php", Some(v)) => {
            let short = v.replace('.', "");
            bin_dir
                .join(format!("php{short}"))
                .join(format!("php-cli{EXE_EXT}"))
        }
        ("php", None) => {
            eprintln!("spin-shim: no PHP version specified. Use .tool-versions or set a default.");
            exit(1);
        }

        // Composer is handled in run_composer() before this function is called
        ("composer", _) => unreachable!(),

        // Node.js tools (node, npm, npx)
        ("node" | "npm" | "npx", Some(v)) => {
            let major = extract_major_version(v);
            resolve_node_binary(bin_dir, major, tool)
        }
        ("node" | "npm" | "npx", None) => {
            find_node_tool_binary(bin_dir, tool)
        }

        // Bun (single version, no version management)
        ("bun" | "bunx", _) => bin_dir.join(format!("{tool}{EXE_EXT}")),

        // Unknown tool - try direct path
        _ => bin_dir.join(format!("{tool}{EXE_EXT}")),
    }
}

/// Resolves path to a Node.js binary (node, npm, npx) for a specific version.
fn resolve_node_binary(bin_dir: &Path, major: &str, name: &str) -> PathBuf {
    #[cfg(windows)]
    {
        let ext = if name == "node" { ".exe" } else { ".cmd" };
        bin_dir.join(format!("node{major}")).join(format!("{name}{ext}"))
    }
    #[cfg(not(windows))]
    {
        bin_dir.join(format!("node{major}")).join("bin").join(name)
    }
}

/// Finds a Node.js tool binary (node, npm, npx) using the default version marker.
fn find_node_tool_binary(bin_dir: &Path, name: &str) -> PathBuf {
    match find_default_version(bin_dir, "node") {
        Some(ver) => resolve_node_binary(bin_dir, &ver, name),
        None => {
            eprintln!("spin-shim: no Node.js version specified. Use .tool-versions or set a default.");
            exit(1);
        }
    }
}

/// Extracts major version from a version string.
/// "22.1.0" -> "22", "22" -> "22"
fn extract_major_version(version: &str) -> &str {
    version.split('.').next().unwrap_or(version)
}

/// Special handling for composer: php + composer.phar
fn run_composer(bin_dir: &Path, php_version: Option<&str>) -> ! {
    let php_binary = resolve_binary_path(bin_dir, "php", php_version);
    let composer_phar = bin_dir.join("composer.phar");

    if !composer_phar.exists() {
        eprintln!(
            "spin-shim: composer.phar not found at {}",
            composer_phar.display()
        );
        exit(1);
    }

    let mut cmd = Command::new(&php_binary);

    // Set PHP_INI_SCAN_DIR for PHP config
    if let Some(v) = &php_version {
        let config_dir = resolve_php_config_dir(bin_dir, v);
        if config_dir.exists() {
            let env_value = format!("{}/", config_dir.display());
            cmd.env("PHP_INI_SCAN_DIR", &env_value);
        }
    }

    let status = cmd
        .arg(&composer_phar)
        .args(env::args().skip(1))
        .status()
        .unwrap_or_else(|e| {
            eprintln!(
                "spin-shim: failed to execute {} {}: {}",
                php_binary.display(),
                composer_phar.display(),
                e
            );
            exit(1);
        });

    exit(status.code().unwrap_or(1));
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
        assert_eq!(
            parse_tool_versions(content, "nodejs"),
            Some("22".to_string())
        );
    }

    #[test]
    fn test_parse_tool_versions_tabs_and_spaces() {
        let content = "php	8.4\nnodejs    22";
        assert_eq!(parse_tool_versions(content, "php"), Some("8.4".to_string()));
        assert_eq!(
            parse_tool_versions(content, "nodejs"),
            Some("22".to_string())
        );
    }

    #[test]
    fn test_parse_tool_versions_empty_lines() {
        let content = "\n\nphp 8.4\n\n";
        assert_eq!(parse_tool_versions(content, "php"), Some("8.4".to_string()));
    }

    #[test]
    fn test_extract_major_version() {
        assert_eq!(extract_major_version("22"), "22");
        assert_eq!(extract_major_version("8"), "8");
    }

    #[test]
    fn test_resolve_binary_path_php() {
        let bin_dir = Path::new("/app/bin");

        let path = resolve_binary_path(bin_dir, "php", Some("8.4"));
        #[cfg(windows)]
        assert_eq!(path, Path::new("/app/bin/php84/php-cli.exe"));
        #[cfg(not(windows))]
        assert_eq!(path, Path::new("/app/bin/php84/php-cli"));
    }

    #[test]
    fn test_resolve_binary_path_node() {
        let bin_dir = Path::new("/app/bin");

        let path = resolve_binary_path(bin_dir, "node", Some("22"));
        #[cfg(windows)]
        assert_eq!(path, Path::new("/app/bin/node22/node.exe"));
        #[cfg(not(windows))]
        assert_eq!(path, Path::new("/app/bin/node22/bin/node"));
    }

    #[test]
    fn test_tool_versions_key() {
        assert_eq!(tool_versions_key("node"), "nodejs");
        assert_eq!(tool_versions_key("npm"), "nodejs");
        assert_eq!(tool_versions_key("npx"), "nodejs");
        assert_eq!(tool_versions_key("composer"), "php");
        assert_eq!(tool_versions_key("php"), "php");
        assert_eq!(tool_versions_key("bun"), "bun");
    }

    #[test]
    fn test_default_marker_key() {
        assert_eq!(default_marker_key("node"), "node");
        assert_eq!(default_marker_key("npm"), "node");
        assert_eq!(default_marker_key("npx"), "node");
        assert_eq!(default_marker_key("composer"), "php");
        assert_eq!(default_marker_key("php"), "php");
        assert_eq!(default_marker_key("bun"), "bun");
    }
}
