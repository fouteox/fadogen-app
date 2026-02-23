//! PHP version persistence.

use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::projects::repository::{ProjectRepository, SqliteProjectRepository};
use crate::domain::services::core::version_repo::version_repo_common;
use crate::domain::services::error::{Result, ServiceError};
use crate::shared::constants::settings as keys;
use sqlx::SqlitePool;
use std::collections::HashSet;

version_repo_common!(
    php,
    "PHP",
    keys::PHP_DEFAULT_VERSION,
    "installed_php_versions",
    "version"
);

pub async fn register_php_version(pool: &SqlitePool, version: &str) -> Result<()> {
    let now = crate::infra::now_rfc3339();
    sqlx::query(
        "INSERT OR REPLACE INTO installed_php_versions (version, installed_at) VALUES (?, ?)",
    )
    .bind(version)
    .bind(now)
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

/// All PHP versions needed for FPM: project versions (with "default" resolved) + default version.
pub async fn get_php_versions_for_fpm(pool: &SqlitePool) -> Result<Vec<String>> {
    let default_version = get_default_php_version(pool).await?;
    let project_versions = SqliteProjectRepository::new(pool.clone())
        .get_distinct_php_versions()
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
