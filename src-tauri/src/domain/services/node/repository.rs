//! Node.js version persistence.

use crate::error::Result;
use crate::shared::constants::settings as keys;
use sqlx::SqlitePool;

pub async fn get_default_node_version(pool: &SqlitePool) -> Result<String> {
    crate::domain::settings::repository::get_setting(pool, keys::NODE_DEFAULT_VERSION)
        .await?
        .ok_or_else(|| crate::error::AppError::InvalidInput("Node default version not set".into()))
}

pub async fn set_default_node_version(pool: &SqlitePool, major: &str) -> Result<()> {
    crate::domain::settings::repository::set_setting(pool, keys::NODE_DEFAULT_VERSION, major).await
}

pub async fn register_node_version(
    pool: &SqlitePool,
    major: &str,
    minor: &str,
    is_default: bool,
) -> Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT OR REPLACE INTO installed_node_versions (major, minor, is_default, installed_at) VALUES (?, ?, ?, ?)",
    )
    .bind(major)
    .bind(minor)
    .bind(is_default)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn unregister_node_version(pool: &SqlitePool, major: &str) -> Result<()> {
    sqlx::query("DELETE FROM installed_node_versions WHERE major = ?")
        .bind(major)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn get_installed_node_versions(pool: &SqlitePool) -> Result<Vec<(String, String)>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT major, minor FROM installed_node_versions ORDER BY major DESC")
            .fetch_all(pool)
            .await?;
    Ok(rows)
}

pub async fn is_node_version_installed(pool: &SqlitePool, major: &str) -> Result<bool> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM installed_node_versions WHERE major = ?)")
            .bind(major)
            .fetch_one(pool)
            .await?;
    Ok(exists)
}
