//! Bun version persistence.

use crate::domain::services::error::Result;
use sqlx::SqlitePool;

pub async fn get_installed_bun_version(pool: &SqlitePool) -> Result<Option<String>> {
    let version: Option<String> =
        sqlx::query_scalar("SELECT version FROM installed_bun WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    Ok(version)
}

pub async fn set_bun_version(pool: &SqlitePool, version: &str) -> Result<()> {
    let now = crate::infra::now_rfc3339();
    sqlx::query(
        "INSERT OR REPLACE INTO installed_bun (id, version, installed_at) VALUES (1, ?, ?)",
    )
    .bind(version)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn remove_bun_version(pool: &SqlitePool) -> Result<()> {
    sqlx::query("DELETE FROM installed_bun WHERE id = 1")
        .execute(pool)
        .await?;
    Ok(())
}
