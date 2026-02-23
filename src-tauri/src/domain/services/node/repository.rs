//! Node.js version persistence.

use crate::domain::services::core::version_repo::version_repo_common;
use crate::domain::services::error::Result;
use crate::shared::constants::settings as keys;
use sqlx::SqlitePool;

version_repo_common!(
    node,
    "Node",
    keys::NODE_DEFAULT_VERSION,
    "installed_node_versions",
    "major"
);

pub async fn register_node_version(
    pool: &SqlitePool,
    major: &str,
    minor: &str,
    is_default: bool,
) -> Result<()> {
    let now = crate::infra::now_rfc3339();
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

pub async fn get_installed_node_versions(pool: &SqlitePool) -> Result<Vec<(String, String)>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT major, minor FROM installed_node_versions ORDER BY major DESC")
            .fetch_all(pool)
            .await?;
    Ok(rows)
}
