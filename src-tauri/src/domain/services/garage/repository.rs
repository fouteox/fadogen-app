//! SQLite repository for Garage service.

use super::model::GarageConfig;
use crate::error::Result;
use sqlx::SqlitePool;

/// Checks if Garage is installed.
pub async fn is_installed(pool: &SqlitePool) -> Result<bool> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM installed_garage WHERE id = 1)")
            .fetch_one(pool)
            .await?;
    Ok(exists)
}

/// Gets the Garage configuration if installed.
pub async fn get_config(pool: &SqlitePool) -> Result<Option<GarageConfig>> {
    let row: Option<GarageRow> = sqlx::query_as(
        "SELECT version, s3_port, auto_start, is_initialized, rpc_secret, installed_at FROM installed_garage WHERE id = 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(GarageRow::into_config))
}

/// Registers Garage as installed.
pub async fn register(pool: &SqlitePool, config: &GarageConfig) -> Result<()> {
    sqlx::query(
        r#"
        INSERT OR REPLACE INTO installed_garage
        (id, version, s3_port, auto_start, is_initialized, rpc_secret, installed_at)
        VALUES (1, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(&config.version)
    .bind(config.s3_port as i64)
    .bind(config.auto_start)
    .bind(config.is_initialized)
    .bind(&config.rpc_secret)
    .bind(&config.installed_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// Unregisters Garage (removes from database).
pub async fn unregister(pool: &SqlitePool) -> Result<()> {
    sqlx::query("DELETE FROM installed_garage WHERE id = 1")
        .execute(pool)
        .await?;
    Ok(())
}

/// Updates Garage configuration.
pub async fn update_config(pool: &SqlitePool, s3_port: u16, auto_start: bool) -> Result<()> {
    sqlx::query("UPDATE installed_garage SET s3_port = ?, auto_start = ? WHERE id = 1")
        .bind(s3_port as i64)
        .bind(auto_start)
        .execute(pool)
        .await?;
    Ok(())
}

/// Marks Garage as initialized after cluster setup.
pub async fn mark_initialized(pool: &SqlitePool) -> Result<()> {
    sqlx::query("UPDATE installed_garage SET is_initialized = 1 WHERE id = 1")
        .execute(pool)
        .await?;
    Ok(())
}

/// Updates the Garage version (after update).
pub async fn update_version(pool: &SqlitePool, version: &str) -> Result<()> {
    sqlx::query("UPDATE installed_garage SET version = ? WHERE id = 1")
        .bind(version)
        .execute(pool)
        .await?;
    Ok(())
}

/// Gets the auto_start setting for Garage.
pub async fn should_auto_start(pool: &SqlitePool) -> Result<bool> {
    let auto_start: Option<bool> =
        sqlx::query_scalar("SELECT auto_start FROM installed_garage WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    Ok(auto_start.unwrap_or(false))
}

// ============================================================================
// INTERNAL
// ============================================================================

#[derive(sqlx::FromRow)]
struct GarageRow {
    version: String,
    s3_port: i64,
    auto_start: bool,
    is_initialized: bool,
    rpc_secret: String,
    installed_at: String,
}

impl GarageRow {
    fn into_config(self) -> GarageConfig {
        GarageConfig {
            version: self.version,
            s3_port: self.s3_port as u16,
            auto_start: self.auto_start,
            is_initialized: self.is_initialized,
            rpc_secret: self.rpc_secret,
            installed_at: self.installed_at,
        }
    }
}
