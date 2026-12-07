//! Composer extraction module.
//!
//! Installs the bundled composer.phar when it is newer than the installed one.

use std::path::Path;

use log::info;
use sqlx::SqlitePool;

use super::repository as composer_repo;
use crate::domain::services::error::Result;
use crate::infra::paths;

/// Installs the bundled composer.phar unless the installed one is at least as
/// recent, then records the version in place. The versions come from the
/// phars themselves, not from the app version: `setup:binaries` refreshes the
/// resource of a development build whose version never moves, and an update
/// of the app leaves alone a Composer the user already updated past the
/// bundled one.
pub async fn ensure_bundled_composer_extracted(pool: &SqlitePool) -> Result<()> {
    let phar_path = paths::composer_phar_path()?;
    let source_path = paths::resolve_resource("resources/composer.phar")?;

    let installed = phar_version(&phar_path);
    let mut current = installed.clone();
    if needs_bundled(installed.as_deref(), phar_version(&source_path).as_deref()) {
        info!("[Composer] Installing the bundled Composer...");
        tokio::fs::create_dir_all(paths::bin_dir()?).await?;
        tokio::fs::copy(&source_path, &phar_path).await?;
        current = phar_version(&phar_path);
        info!(
            "[Composer] Composer {} installed",
            current.as_deref().unwrap_or("unknown")
        );
    }

    let current = current.unwrap_or_else(|| "unknown".to_string());
    if composer_repo::get_installed_composer_version(pool)
        .await?
        .as_deref()
        != Some(current.as_str())
    {
        composer_repo::set_composer_version(pool, &current).await?;
    }
    Ok(())
}

/// Whether the bundled phar replaces the installed one: when nothing usable
/// is installed, or when the bundled one is newer. An unreadable resource
/// never replaces a working Composer.
fn needs_bundled(installed: Option<&str>, bundled: Option<&str>) -> bool {
    match (
        installed.and_then(version_parts),
        bundled.and_then(version_parts),
    ) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(installed), Some(bundled)) => installed < bundled,
    }
}

/// `X.Y.Z` as three numbers, compared in that order.
fn version_parts(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.').map(|part| part.parse::<u64>().ok());
    let parsed = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(parsed)
}

/// The version a phar declares, `None` when the file is missing or carries
/// none.
///
/// Composer's phar stores its entries uncompressed, so the source of
/// `src/Composer/Composer.php`, which holds `const VERSION = 'X.Y.Z'`, is
/// present as plain text in the file. Since the marker and version are pure
/// ASCII, the raw bytes are searched without UTF-8 conversion.
fn phar_version(phar_path: &Path) -> Option<String> {
    let bytes = std::fs::read(phar_path).ok()?;

    let marker = b"const VERSION = '";
    let pos = bytes.windows(marker.len()).position(|w| w == marker)?;
    let start = pos + marker.len();
    let end = start + bytes[start..].iter().position(|&b| b == b'\'')?;
    let version = std::str::from_utf8(&bytes[start..end]).ok()?;

    fn is_numeric_part(s: &str) -> bool {
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
    }

    let parts: Vec<&str> = version.split('.').collect();
    let is_valid = parts.len() == 3 && parts.iter().all(|p| is_numeric_part(p));
    is_valid.then(|| version.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_bundled_composer_replaces_the_installed_one() {
        assert!(needs_bundled(Some("2.8.12"), Some("2.9.0")));
        assert!(needs_bundled(Some("2.9.9"), Some("2.10.0")));
    }

    #[test]
    fn a_composer_updated_past_the_bundled_one_is_kept() {
        assert!(!needs_bundled(Some("2.9.1"), Some("2.9.0")));
        assert!(!needs_bundled(Some("2.9.0"), Some("2.9.0")));
    }

    #[test]
    fn a_missing_or_unreadable_install_takes_the_bundled_one() {
        assert!(needs_bundled(None, Some("2.9.0")));
        assert!(needs_bundled(Some("2.9"), None));
    }

    #[test]
    fn an_unreadable_resource_never_replaces_a_working_composer() {
        assert!(!needs_bundled(Some("2.9.0"), None));
        assert!(!needs_bundled(Some("2.9.0"), Some("2.10.0-RC1")));
    }

    #[test]
    fn the_version_is_read_from_the_phar_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let phar = temp.path().join("composer.phar");
        std::fs::write(
            &phar,
            b"<?php\x00class Composer { const VERSION = '2.9.3'; }",
        )
        .unwrap();

        assert_eq!(phar_version(&phar).as_deref(), Some("2.9.3"));
        assert_eq!(phar_version(&temp.path().join("missing.phar")), None);
    }
}
