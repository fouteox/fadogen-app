//! SQLite repository for Reverb service.

use super::model::ReverbConfig;
use crate::error::Result;
use sqlx::SqlitePool;

/// Checks if Reverb is installed.
pub async fn is_installed(pool: &SqlitePool) -> Result<bool> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM installed_reverb WHERE id = 1)")
            .fetch_one(pool)
            .await?;
    Ok(exists)
}

/// Gets the Reverb configuration if installed.
pub async fn get_config(pool: &SqlitePool) -> Result<Option<ReverbConfig>> {
    let row: Option<ReverbRow> =
        sqlx::query_as("SELECT version, port, auto_start, installed_at FROM installed_reverb WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    Ok(row.map(ReverbRow::into_config))
}

/// Registers Reverb as installed.
pub async fn register(pool: &SqlitePool, config: &ReverbConfig) -> Result<()> {
    sqlx::query(
        r#"
        INSERT OR REPLACE INTO installed_reverb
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

/// Unregisters Reverb (removes from database).
pub async fn unregister(pool: &SqlitePool) -> Result<()> {
    sqlx::query("DELETE FROM installed_reverb WHERE id = 1")
        .execute(pool)
        .await?;
    Ok(())
}

/// Updates Reverb configuration.
pub async fn update_config(pool: &SqlitePool, port: u16, auto_start: bool) -> Result<()> {
    sqlx::query("UPDATE installed_reverb SET port = ?, auto_start = ? WHERE id = 1")
        .bind(port as i64)
        .bind(auto_start)
        .execute(pool)
        .await?;
    Ok(())
}

/// Updates the Reverb version (after update).
pub async fn update_version(pool: &SqlitePool, version: &str) -> Result<()> {
    sqlx::query("UPDATE installed_reverb SET version = ? WHERE id = 1")
        .bind(version)
        .execute(pool)
        .await?;
    Ok(())
}

/// Gets the auto_start setting for Reverb.
pub async fn should_auto_start(pool: &SqlitePool) -> Result<bool> {
    let auto_start: Option<bool> =
        sqlx::query_scalar("SELECT auto_start FROM installed_reverb WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    Ok(auto_start.unwrap_or(false))
}

// ============================================================================
// INTERNAL
// ============================================================================

#[derive(sqlx::FromRow)]
struct ReverbRow {
    version: String,
    port: i64,
    auto_start: bool,
    installed_at: String,
}

impl ReverbRow {
    fn into_config(self) -> ReverbConfig {
        ReverbConfig {
            version: self.version,
            port: self.port as u16,
            auto_start: self.auto_start,
            installed_at: self.installed_at,
        }
    }
}
