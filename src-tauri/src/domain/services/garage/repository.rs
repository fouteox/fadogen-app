//! SQLite repository for Garage service.

use super::model::GarageConfig;
use crate::domain::services::core::singleton_repo::singleton_repository;
use crate::domain::services::error::Result;
use sqlx::SqlitePool;

singleton_repository!("installed_garage", "s3_port");

/// Gets the Garage configuration if installed.
pub async fn get_config(pool: &SqlitePool) -> Result<Option<GarageConfig>> {
    let row: Option<GarageRow> = sqlx::query_as(
        "SELECT version, archive_sha256, s3_port, auto_start, is_initialized, rpc_secret, installed_at FROM installed_garage WHERE id = 1",
    )
    .fetch_optional(pool)
    .await?;
    row.map(GarageRow::into_config).transpose()
}

/// Registers Garage as installed.
pub async fn register(pool: &SqlitePool, config: &GarageConfig) -> Result<()> {
    sqlx::query(
        r#"
        INSERT OR REPLACE INTO installed_garage
        (id, version, archive_sha256, s3_port, auto_start, is_initialized, rpc_secret, installed_at)
        VALUES (1, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(&config.version)
    .bind(&config.archive_sha256)
    .bind(i64::from(config.s3_port))
    .bind(config.auto_start)
    .bind(config.is_initialized)
    .bind(&config.rpc_secret)
    .bind(&config.installed_at)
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

// ============================================================================
// INTERNAL
// ============================================================================

#[derive(sqlx::FromRow)]
struct GarageRow {
    version: String,
    archive_sha256: String,
    s3_port: i64,
    auto_start: bool,
    is_initialized: bool,
    rpc_secret: String,
    installed_at: String,
}

impl GarageRow {
    fn into_config(self) -> Result<GarageConfig> {
        Ok(GarageConfig {
            version: self.version,
            archive_sha256: self.archive_sha256,
            s3_port: u16::try_from(self.s3_port).map_err(|_| {
                crate::domain::services::error::ServiceError::InvalidInput(format!(
                    "Invalid port value in database: {}",
                    self.s3_port
                ))
            })?,
            auto_start: self.auto_start,
            is_initialized: self.is_initialized,
            rpc_secret: self.rpc_secret,
            installed_at: self.installed_at,
        })
    }
}
