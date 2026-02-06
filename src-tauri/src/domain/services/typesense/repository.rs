//! SQLite repository for Typesense service.

use super::model::TypesenseConfig;
use crate::error::Result;
use sqlx::SqlitePool;

/// Checks if Typesense is installed.
pub async fn is_installed(pool: &SqlitePool) -> Result<bool> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM installed_typesense WHERE id = 1)")
            .fetch_one(pool)
            .await?;
    Ok(exists)
}

/// Gets the Typesense configuration if installed.
pub async fn get_config(pool: &SqlitePool) -> Result<Option<TypesenseConfig>> {
    let row: Option<TypesenseRow> = sqlx::query_as(
        "SELECT version, port, auto_start, installed_at FROM installed_typesense WHERE id = 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(TypesenseRow::into_config))
}

/// Registers Typesense as installed.
pub async fn register(pool: &SqlitePool, config: &TypesenseConfig) -> Result<()> {
    sqlx::query(
        r#"
        INSERT OR REPLACE INTO installed_typesense
        (id, version, port, auto_start, installed_at)
        VALUES (1, ?, ?, ?, ?)
        "#,
    )
    .bind(&config.version)
    .bind(config.port as i64)
    .bind(config.auto_start)
    .bind(&config.installed_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// Unregisters Typesense (removes from database).
pub async fn unregister(pool: &SqlitePool) -> Result<()> {
    sqlx::query("DELETE FROM installed_typesense WHERE id = 1")
        .execute(pool)
        .await?;
    Ok(())
}

/// Updates Typesense configuration.
pub async fn update_config(pool: &SqlitePool, port: u16, auto_start: bool) -> Result<()> {
    sqlx::query("UPDATE installed_typesense SET port = ?, auto_start = ? WHERE id = 1")
        .bind(port as i64)
        .bind(auto_start)
        .execute(pool)
        .await?;
    Ok(())
}

/// Updates the Typesense version (after update).
pub async fn update_version(pool: &SqlitePool, version: &str) -> Result<()> {
    sqlx::query("UPDATE installed_typesense SET version = ? WHERE id = 1")
        .bind(version)
        .execute(pool)
        .await?;
    Ok(())
}

/// Gets the auto_start setting for Typesense.
pub async fn should_auto_start(pool: &SqlitePool) -> Result<bool> {
    let auto_start: Option<bool> =
        sqlx::query_scalar("SELECT auto_start FROM installed_typesense WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    Ok(auto_start.unwrap_or(false))
}

// ============================================================================
// INTERNAL
// ============================================================================

#[derive(sqlx::FromRow)]
struct TypesenseRow {
    version: String,
    port: i64,
    auto_start: bool,
    installed_at: String,
}

impl TypesenseRow {
    fn into_config(self) -> TypesenseConfig {
        TypesenseConfig {
            version: self.version,
            port: self.port as u16,
            auto_start: self.auto_start,
            installed_at: self.installed_at,
        }
    }
}
