//! PHP version persistence.

use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::services::core::version_repo::version_repo_common;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::php::model::DISPLAY_NAME;
use sqlx::SqlitePool;
use std::collections::HashSet;

version_repo_common!(
    php,
    DISPLAY_NAME,
    "SELECT php_default_version FROM settings WHERE id = 1",
    "UPDATE settings SET php_default_version = ? WHERE id = 1",
    "installed_php_versions",
    "version"
);

/// Registers an installed PHP minor with the patch and the archive it was
/// extracted from.
pub async fn register_php_version(
    pool: &SqlitePool,
    version: &str,
    installed_patch: Option<&str>,
    archive_sha256: Option<&str>,
) -> Result<()> {
    let now = crate::infra::now_rfc3339();
    sqlx::query(
        "INSERT OR REPLACE INTO installed_php_versions \
         (version, installed_at, installed_patch, archive_sha256) VALUES (?, ?, ?, ?)",
    )
    .bind(version)
    .bind(now)
    .bind(installed_patch)
    .bind(archive_sha256)
    .execute(pool)
    .await?;
    Ok(())
}

/// The SHA-256 of the archive an installed PHP minor was extracted from, if
/// the row records one.
pub async fn get_installed_php_archive(pool: &SqlitePool, version: &str) -> Result<Option<String>> {
    let archive: Option<String> =
        sqlx::query_scalar("SELECT archive_sha256 FROM installed_php_versions WHERE version = ?")
            .bind(version)
            .fetch_optional(pool)
            .await?
            .flatten();
    Ok(archive)
}

/// Returns the persisted installed patch for a PHP version, if known.
///
/// Returns `None` both when the version is absent and when its patch has not
/// been recorded yet (legacy rows / bundled default registered without
/// metadata); callers backfill the latter on first read.
pub async fn get_installed_php_patch(pool: &SqlitePool, version: &str) -> Result<Option<String>> {
    let patch: Option<String> =
        sqlx::query_scalar("SELECT installed_patch FROM installed_php_versions WHERE version = ?")
            .bind(version)
            .fetch_optional(pool)
            .await?
            .flatten();
    Ok(patch)
}

/// Persists the installed patch for an already-registered PHP version.
pub async fn set_installed_php_patch(pool: &SqlitePool, version: &str, patch: &str) -> Result<()> {
    sqlx::query("UPDATE installed_php_versions SET installed_patch = ? WHERE version = ?")
        .bind(patch)
        .bind(version)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn get_installed_php_versions(pool: &SqlitePool) -> Result<Vec<String>> {
    let versions: Vec<String> =
        sqlx::query_scalar("SELECT version FROM installed_php_versions ORDER BY version")
            .fetch_all(pool)
            .await?;
    Ok(versions)
}

/// All PHP versions needed for FPM: the NATIVE projects' versions (with
/// "default" resolved) plus the default version. A container project runs
/// PHP in its pod, so it adds no FPM, and no FPM ever stops for a mode
/// (ADR 0025): this set only ever grows a version, it never takes one away
/// from a running FPM.
pub async fn get_php_versions_for_fpm(pool: &SqlitePool) -> Result<Vec<String>> {
    let default_version = get_default_php_version(pool).await?;
    let project_versions = SqliteProjectRepository::new(pool.clone())
        .get_distinct_native_php_versions()
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;

    let mut versions: HashSet<String> = project_versions
        .into_iter()
        .map(|v| {
            if v == VERSION_DEFAULT {
                default_version.clone()
            } else {
                v
            }
        })
        .collect();

    versions.insert(default_version);

    let mut result: Vec<String> = versions.into_iter().collect();
    result.sort();
    Ok(result)
}
