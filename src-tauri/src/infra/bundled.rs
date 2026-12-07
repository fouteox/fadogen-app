//! Bundled binary detection and extraction.

use log::{debug, info};
use std::path::PathBuf;

use super::error::{InfraError, Result};
use super::files::{self, Mode};
use super::paths;

/// Detects the bundled PHP version from resources directory.
/// Scans for files matching php-X.Y.tar.gz or php-X.Y.zip.
pub fn detect_bundled_php() -> Result<String> {
    detect_bundled_version("php-", parse_php_version)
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

/// Installs the bundled binary `binary_name` of the resources at `dest_path`,
/// executable, unless `dest_path` already holds the same bytes.
///
/// The comparison is by content, not by app version: a development build
/// keeps its version while `setup:binaries` rebuilds its resources, and a
/// release that bumps nothing in a binary leaves the installed copy alone.
/// It reads both files, tens of megabytes for Caddy, so it runs on the
/// blocking pool.
pub async fn extract_bundled_binary(
    label: &'static str,
    binary_name: String,
    dest_path: PathBuf,
) -> Result<()> {
    let source_path = paths::resolve_resource(&format!("resources/{}", binary_name))?;

    let installed = tokio::task::spawn_blocking(move || {
        files::install_copy(&source_path, &dest_path, Mode::Executable)
            .map(|changed| (changed, dest_path))
    })
    .await
    .map_err(|e| InfraError::Path(format!("{label} extraction task panicked: {e}")))?;

    match installed? {
        (true, dest) => info!(
            "[{} Extract] Installed the bundled binary at {}",
            label,
            dest.display()
        ),
        (false, dest) => debug!(
            "[{} Extract] Bundled binary already installed at {}",
            label,
            dest.display()
        ),
    }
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
}
