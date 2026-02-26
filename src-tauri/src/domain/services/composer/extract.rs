//! Composer extraction module.
//!
//! Handles extraction of bundled composer.phar at first launch.

use std::path::Path;

use log::info;
use sqlx::SqlitePool;

use super::repository as composer_repo;
use crate::domain::services::error::Result;
use crate::infra::paths;

/// Extracts bundled composer.phar at first launch.
pub async fn ensure_bundled_composer_extracted(pool: &SqlitePool, force: bool) -> Result<()> {
    let phar_path = paths::composer_phar_path()?;

    if !force && phar_path.exists() {
        if composer_repo::get_installed_composer_version(pool)
            .await?
            .is_none()
        {
            let version = read_phar_version(&phar_path);
            composer_repo::set_composer_version(pool, &version).await?;
        }
        return Ok(());
    }

    info!("[Composer] Extracting bundled Composer...");

    let source_path = paths::resolve_resource("resources/composer.phar")?;
    let bin_dir = paths::bin_dir()?;
    tokio::fs::create_dir_all(&bin_dir).await?;
    tokio::fs::copy(&source_path, &phar_path).await?;

    let version = read_phar_version(&phar_path);
    composer_repo::set_composer_version(pool, &version).await?;
    info!("[Composer] Composer {} extracted successfully", version);

    Ok(())
}

fn read_phar_version(phar_path: &Path) -> String {
    extract_version_from_phar_bytes(phar_path).unwrap_or_else(|| "unknown".to_string())
}

/// Extracts version by scanning the phar file bytes directly.
///
/// Composer's phar stores its entries uncompressed, so the source of
/// `src/Composer/Composer.php` (containing `const VERSION = 'X.Y.Z'`)
/// is present as plain text in the file. Since the marker and version
/// are pure ASCII, we search the raw bytes without UTF-8 conversion.
fn extract_version_from_phar_bytes(phar_path: &Path) -> Option<String> {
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
