//! PHP version persistence.

use crate::domain::projects::repository::{ProjectRepository, SqliteProjectRepository};
use crate::error::Result;
use crate::shared::constants::{self, settings as keys};
use sqlx::SqlitePool;
use std::collections::HashSet;

pub async fn get_default_php_version(pool: &SqlitePool) -> Result<String> {
    crate::domain::settings::repository::get_setting(pool, keys::PHP_DEFAULT_VERSION)
        .await?
        .ok_or_else(|| crate::error::AppError::InvalidInput("PHP default version not set".into()))
}

pub async fn set_default_php_version(pool: &SqlitePool, version: &str) -> Result<()> {
    crate::domain::settings::repository::set_setting(pool, keys::PHP_DEFAULT_VERSION, version).await
}

pub async fn register_php_version(pool: &SqlitePool, version: &str) -> Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT OR REPLACE INTO installed_php_versions (version, installed_at) VALUES (?, ?)",
    )
    .bind(version)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn unregister_php_version(pool: &SqlitePool, version: &str) -> Result<()> {
    sqlx::query("DELETE FROM installed_php_versions WHERE version = ?")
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

pub async fn is_php_version_installed(pool: &SqlitePool, version: &str) -> Result<bool> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM installed_php_versions WHERE version = ?)")
            .bind(version)
            .fetch_one(pool)
            .await?;
    Ok(exists)
}

/// All PHP versions needed for FPM: project versions (with "default" resolved) + default version.
pub async fn get_php_versions_for_fpm(pool: &SqlitePool) -> Result<Vec<String>> {
    let default_version = get_default_php_version(pool).await?;
    let project_versions = SqliteProjectRepository::new(pool.clone())
        .get_distinct_php_versions()
        .await?;

    let mut versions: HashSet<String> = project_versions
        .into_iter()
        .map(|v| {
            if v == constants::VERSION_DEFAULT {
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
