//! SQLite repository for datastore services.

use super::model::{ServiceType, ServiceVersion};
use crate::error::{AppError, Result};
use sqlx::SqlitePool;
use std::str::FromStr;

/// Registers an installed service version.
pub async fn register_service(pool: &SqlitePool, service: &ServiceVersion) -> Result<()> {
    sqlx::query(
        r#"
        INSERT OR REPLACE INTO installed_services
        (id, service_type, major, minor, port, auto_start, installed_at)
        VALUES (?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(&service.id)
    .bind(service.service_type.as_str())
    .bind(&service.major)
    .bind(&service.minor)
    .bind(service.port as i64)
    .bind(service.auto_start)
    .bind(&service.installed_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// Unregisters a service version.
pub async fn unregister_service(pool: &SqlitePool, id: &str) -> Result<()> {
    sqlx::query("DELETE FROM installed_services WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Gets all installed services.
pub async fn get_all_services(pool: &SqlitePool) -> Result<Vec<ServiceVersion>> {
    let rows: Vec<ServiceRow> = sqlx::query_as(
        "SELECT id, service_type, major, minor, port, auto_start, installed_at FROM installed_services ORDER BY service_type, major",
    )
    .fetch_all(pool)
    .await?;

    rows.into_iter().map(ServiceRow::into_service).collect()
}

/// Gets services with auto_start=true.
pub async fn get_auto_start_services(pool: &SqlitePool) -> Result<Vec<ServiceVersion>> {
    let rows: Vec<ServiceRow> = sqlx::query_as(
        "SELECT id, service_type, major, minor, port, auto_start, installed_at FROM installed_services WHERE auto_start = 1 ORDER BY service_type, major",
    )
    .fetch_all(pool)
    .await?;

    rows.into_iter().map(ServiceRow::into_service).collect()
}

/// Gets a specific service by ID.
pub async fn get_service(pool: &SqlitePool, id: &str) -> Result<Option<ServiceVersion>> {
    let row: Option<ServiceRow> = sqlx::query_as(
        "SELECT id, service_type, major, minor, port, auto_start, installed_at FROM installed_services WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;

    row.map(ServiceRow::into_service).transpose()
}

/// Checks if a service version is installed.
pub async fn is_service_installed(
    pool: &SqlitePool,
    service_type: ServiceType,
    major: &str,
) -> Result<bool> {
    let id = ServiceVersion::make_id(service_type, major);
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM installed_services WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await?;
    Ok(count.0 > 0)
}

/// Updates service configuration (port, auto_start).
pub async fn update_service_config(
    pool: &SqlitePool,
    id: &str,
    port: u16,
    auto_start: bool,
) -> Result<()> {
    let result = sqlx::query("UPDATE installed_services SET port = ?, auto_start = ? WHERE id = ?")
        .bind(port as i64)
        .bind(auto_start)
        .bind(id)
        .execute(pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::ServiceNotFound(id.to_string()));
    }
    Ok(())
}

/// Updates the minor version of a service (after update).
pub async fn update_service_minor(pool: &SqlitePool, id: &str, minor: &str) -> Result<()> {
    let result = sqlx::query("UPDATE installed_services SET minor = ? WHERE id = ?")
        .bind(minor)
        .bind(id)
        .execute(pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::ServiceNotFound(id.to_string()));
    }
    Ok(())
}

/// Gets all ports used by installed services.
pub async fn get_all_service_ports(pool: &SqlitePool) -> Result<Vec<(String, u16)>> {
    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT id, port FROM installed_services ORDER BY port")
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().map(|(id, p)| (id, p as u16)).collect())
}

/// Gets ports used by services of a specific type.
pub async fn get_ports_by_type(pool: &SqlitePool, service_type: ServiceType) -> Result<Vec<u16>> {
    let rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT port FROM installed_services WHERE service_type = ? ORDER BY port",
    )
    .bind(service_type.as_str())
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(p,)| p as u16).collect())
}

// ============================================================================
// INTERNAL
// ============================================================================

#[derive(sqlx::FromRow)]
struct ServiceRow {
    id: String,
    service_type: String,
    major: String,
    minor: String,
    port: i64,
    auto_start: bool,
    installed_at: String,
}

impl ServiceRow {
    fn into_service(self) -> Result<ServiceVersion> {
        let service_type = ServiceType::from_str(&self.service_type)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        Ok(ServiceVersion {
            id: self.id,
            service_type,
            major: self.major,
            minor: self.minor,
            port: self.port as u16,
            auto_start: self.auto_start,
            installed_at: self.installed_at,
        })
    }
}
