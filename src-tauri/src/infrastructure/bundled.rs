//! Bundled version detection (pure functions, no state).

use crate::error::{AppError, Result};
use log::debug;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

/// Detects the bundled PHP version from resources directory.
/// Scans for files matching php-X.Y.tar.gz or php-X.Y.zip.
pub fn detect_bundled_php(app: &AppHandle) -> Result<String> {
    detect_bundled_version(app, "php-", parse_php_version)
}

/// Detects the bundled Node.js major version from resources directory.
/// Scans for files matching node-XX.tar.gz or node-XX.zip.
pub fn detect_bundled_node(app: &AppHandle) -> Result<String> {
    detect_bundled_version(app, "node-", parse_node_version)
}

fn detect_bundled_version(
    app: &AppHandle,
    prefix: &str,
    parser: fn(&str) -> Option<String>,
) -> Result<String> {
    let resource_dirs = get_resource_dirs(app)?;

    for resource_dir in &resource_dirs {
        if !resource_dir.exists() {
            continue;
        }

        debug!("[Bundled] Scanning: {}", resource_dir.display());

        if let Ok(entries) = std::fs::read_dir(resource_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if let Some(version) = parser(&name) {
                    debug!("[Bundled] Found {}* version: {}", prefix, version);
                    return Ok(version);
                }
            }
        }
    }

    Err(AppError::Path(format!(
        "No bundled {}* archive found in resources",
        prefix
    )))
}

/// Returns resource directories to scan (production + dev fallback).
fn get_resource_dirs(app: &AppHandle) -> Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();

    // Production: Tauri resource directory
    if let Ok(resource_dir) = app.path().resource_dir() {
        dirs.push(resource_dir);
    }

    // Dev fallback: CARGO_MANIFEST_DIR/resources
    let dev_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources");
    if dev_path.exists() {
        dirs.push(dev_path);
    }

    Ok(dirs)
}

/// Parses PHP version from archive filename (e.g., "php-8.4.tar.gz" -> "8.4").
fn parse_php_version(filename: &str) -> Option<String> {
    let name = filename.strip_prefix("php-")?;
    let name = name
        .strip_suffix(".tar.gz")
        .or_else(|| name.strip_suffix(".zip"))?;

    let version: String = name
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();

    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() >= 2
        && parts[0].chars().all(|c| c.is_ascii_digit())
        && parts[1].chars().all(|c| c.is_ascii_digit())
    {
        Some(format!("{}.{}", parts[0], parts[1]))
    } else {
        None
    }
}

/// Parses Node.js version from archive filename (e.g., "node-22.tar.gz" -> "22").
fn parse_node_version(filename: &str) -> Option<String> {
    let name = filename.strip_prefix("node-")?;
    let name = name
        .strip_suffix(".tar.gz")
        .or_else(|| name.strip_suffix(".zip"))?;

    let version: String = name.chars().take_while(|c| c.is_ascii_digit()).collect();

    if !version.is_empty() && version.chars().all(|c| c.is_ascii_digit()) {
        Some(version)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_php_version() {
        assert_eq!(parse_php_version("php-8.4.tar.gz"), Some("8.4".to_string()));
        assert_eq!(parse_php_version("php-8.3.zip"), Some("8.3".to_string()));
        assert_eq!(parse_php_version("node-22.tar.gz"), None);
        assert_eq!(parse_php_version("invalid"), None);
    }

    #[test]
    fn test_parse_node_version() {
        assert_eq!(parse_node_version("node-22.tar.gz"), Some("22".to_string()));
        assert_eq!(parse_node_version("node-20.zip"), Some("20".to_string()));
        assert_eq!(parse_node_version("php-8.4.tar.gz"), None);
        assert_eq!(parse_node_version("invalid"), None);
    }
}
