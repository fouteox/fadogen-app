//! Bundled binary detection and extraction.

use log::{debug, info};
use std::path::{Path, PathBuf};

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

/// When an installed copy of a bundled binary is checked against its
/// resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refresh {
    /// Compare with the resource and replace a copy that differs.
    Compare,
    /// Install a missing copy and leave a present one alone.
    IfMissing,
}

impl Refresh {
    /// The rule of one launch. A release cannot change its resources without
    /// changing its version, so its copies are compared on the first launch
    /// of a version only, and other launches read none of their tens of
    /// megabytes. A development build keeps its version while
    /// `setup:binaries` rebuilds its resources, so it compares every time.
    pub fn for_launch(app_version_changed: bool) -> Self {
        if app_version_changed || cfg!(debug_assertions) {
            Self::Compare
        } else {
            Self::IfMissing
        }
    }
}

/// Installs the bundled binary `binary_name` of the resources at `dest_path`,
/// executable, as `refresh` decides. It reads both files, tens of megabytes
/// for Caddy, so it runs on the blocking pool.
pub async fn extract_bundled_binary(
    label: &'static str,
    binary_name: String,
    dest_path: PathBuf,
    refresh: Refresh,
) -> Result<()> {
    let source_path = paths::resolve_resource(&format!("resources/{}", binary_name))?;

    let installed = tokio::task::spawn_blocking(move || {
        install_bundled(&source_path, &dest_path, refresh).map(|changed| (changed, dest_path))
    })
    .await
    .map_err(|e| {
        InfraError::Io(std::io::Error::other(format!(
            "{label} extraction task panicked: {e}"
        )))
    })?;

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

/// Puts the resource at `source` at `dest`, executable, unless `refresh`
/// leaves a present copy alone or `dest` already holds the same bytes, and
/// reports whether it changed anything.
fn install_bundled(source: &Path, dest: &Path, refresh: Refresh) -> Result<bool> {
    if refresh == Refresh::IfMissing && dest.exists() {
        return Ok(false);
    }
    Ok(files::install_copy(source, dest, Mode::Executable)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resource_and_copy(resource: &[u8], copy: &[u8]) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("caddy");
        let dest = temp.path().join("bin").join("caddy");
        std::fs::write(&source, resource).unwrap();
        std::fs::create_dir(temp.path().join("bin")).unwrap();
        std::fs::write(&dest, copy).unwrap();
        (temp, source, dest)
    }

    /// Issue #408: a development build kept the copy it extracted once,
    /// whatever `setup:binaries` rebuilt since.
    #[test]
    fn a_stale_copy_is_replaced_when_compared() {
        let (_temp, source, dest) = resource_and_copy(b"rebuilt", b"stale");

        assert!(install_bundled(&source, &dest, Refresh::Compare).unwrap());
        assert_eq!(std::fs::read(&dest).unwrap(), b"rebuilt");
    }

    #[test]
    fn a_present_copy_is_left_alone_between_two_versions() {
        let (_temp, source, dest) = resource_and_copy(b"rebuilt", b"installed");

        assert!(!install_bundled(&source, &dest, Refresh::IfMissing).unwrap());
        assert_eq!(std::fs::read(&dest).unwrap(), b"installed");
    }

    #[test]
    fn a_missing_copy_is_installed_whatever_the_rule() {
        for refresh in [Refresh::Compare, Refresh::IfMissing] {
            let (_temp, source, dest) = resource_and_copy(b"bundled", b"");
            std::fs::remove_file(&dest).unwrap();

            assert!(install_bundled(&source, &dest, refresh).unwrap());
            assert_eq!(std::fs::read(&dest).unwrap(), b"bundled");
        }
    }

    #[test]
    fn a_development_build_compares_on_every_launch() {
        assert_eq!(Refresh::for_launch(true), Refresh::Compare);
        let between_versions = if cfg!(debug_assertions) {
            Refresh::Compare
        } else {
            Refresh::IfMissing
        };
        assert_eq!(Refresh::for_launch(false), between_versions);
    }

    #[test]
    fn test_parse_php_version() {
        assert_eq!(parse_php_version("php-8.4.tar.gz"), Some("8.4".to_string()));
        assert_eq!(parse_php_version("php-8.3.zip"), Some("8.3".to_string()));
        assert_eq!(parse_php_version("node-22.tar.gz"), None);
        assert_eq!(parse_php_version("invalid"), None);
    }
}
