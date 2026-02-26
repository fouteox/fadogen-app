//! Bundled binary detection and extraction.

use log::{debug, info};
use std::path::Path;

use super::error::{InfraError, Result};
use super::{archive, paths};

/// Detects the bundled PHP version from resources directory.
/// Scans for files matching php-X.Y.tar.gz or php-X.Y.zip.
pub fn detect_bundled_php() -> Result<String> {
    detect_bundled_version("php-", parse_php_version)
}

/// Detects the bundled Node.js major version from resources directory.
/// Scans for files matching node-XX.tar.gz or node-XX.zip.
pub fn detect_bundled_node() -> Result<String> {
    detect_bundled_version("node-", parse_node_version)
}

fn detect_bundled_version(prefix: &str, parser: fn(&str) -> Option<String>) -> Result<String> {
    let resource_dir = paths::resolve_resource("resources")?;

    debug!("[Bundled] Scanning: {}", resource_dir.display());

    if let Ok(entries) = std::fs::read_dir(&resource_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(version) = parser(&name) {
                debug!("[Bundled] Found {}* version: {}", prefix, version);
                return Ok(version);
            }
        }
    }

    Err(InfraError::Path(format!(
        "No bundled {}* archive found in resources",
        prefix
    )))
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

    if version.is_empty() {
        None
    } else {
        Some(version)
    }
}

/// Copies a bundled binary from resources to its destination path.
///
/// Skips extraction if the destination already exists and `force` is false.
/// When `force` is true, re-extracts even if the destination exists (app update scenario).
/// Sets executable permissions on Unix systems.
pub fn extract_bundled_binary(
    label: &str,
    binary_name: &str,
    dest_path: &Path,
    force: bool,
) -> Result<()> {
    if !force && dest_path.exists() {
        debug!(
            "[{} Extract] Binary already available at {}",
            label,
            dest_path.display()
        );
        return Ok(());
    }

    if force {
        info!("[{} Extract] Updating {} binary...", label, label);
    } else {
        info!("[{} Extract] Extracting bundled {} binary...", label, label);
    }

    let source_path = paths::resolve_resource(&format!("resources/{}", binary_name))?;

    if let Some(parent) = dest_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    std::fs::copy(&source_path, dest_path)?;
    archive::set_executable(dest_path)?;

    if !dest_path.exists() {
        return Err(InfraError::Path(format!(
            "Copy failed: {} binary not created at {}",
            label,
            dest_path.display()
        )));
    }

    info!("[{} Extract] Binary copied successfully", label);
    Ok(())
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
