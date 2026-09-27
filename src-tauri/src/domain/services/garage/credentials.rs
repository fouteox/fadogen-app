//! The block of variables the Garage page offers to copy into a project's
//! `.env`.

use super::{SERVICE, repository};
use crate::domain::projects::generation::garage_env_values;
use crate::domain::services::core::ServiceCredentials;
use crate::domain::services::error::{Result, ServiceError};
use sqlx::SqlitePool;

/// Stands for the bucket in the block. The page knows no project, where the
/// generation names each bucket after the project's hostname. The name is a
/// valid S3 one that reads as an example: pasted unchanged, it names a bucket
/// the native Garage does not have, and one a Garage member creates.
pub const BUCKET_PLACEHOLDER: &str = "your-bucket-name";

/// The block for a Garage listening on `s3_port`: the keys the generation
/// writes to address it, without the project's choice of its default disk.
pub fn for_port(s3_port: u16) -> ServiceCredentials {
    ServiceCredentials::from_env_values(garage_env_values(s3_port, BUCKET_PLACEHOLDER))
}

/// The block for the installed Garage, on the port its configuration holds.
///
/// A configuration that cannot be read is an error of its own, never taken
/// for an absent Garage: the generation falls back to the default port in
/// both cases, where the page must not offer an address nothing may listen
/// on.
pub async fn installed(pool: &SqlitePool) -> Result<ServiceCredentials> {
    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| ServiceError::NotInstalled(SERVICE.display_name().into()))?;
    Ok(for_port(config.s3_port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::services::garage::model::GarageConfig;
    use crate::domain::services::mode::env_services::{Dialect, derive_services};

    async fn migrated_pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        pool
    }

    async fn installed_on(s3_port: u16) -> SqlitePool {
        let pool = migrated_pool().await;
        repository::register(
            &pool,
            &GarageConfig {
                version: "2.1.0".into(),
                archive_sha256: "a".repeat(64),
                s3_port,
                auto_start: false,
                is_initialized: true,
                rpc_secret: "secret".into(),
                installed_at: "2026-09-22T00:00:00Z".into(),
            },
        )
        .await
        .unwrap();
        pool
    }

    #[test]
    fn the_container_mode_takes_a_pasted_block_for_the_garage_of_fadogen() {
        let block = for_port(3910);

        let shared = derive_services(&block.env_string, Dialect::Laravel).shared;

        assert!(shared.uses_fadogen_garage(), "{}", block.env_string);
    }

    #[tokio::test]
    async fn the_block_addresses_the_port_the_installed_garage_listens_on() {
        let pool = installed_on(3910).await;

        let block = installed(&pool)
            .await
            .expect("an installed Garage has a block");

        assert_eq!(block.env_string, for_port(3910).env_string);
    }

    #[tokio::test]
    async fn an_absent_garage_has_no_block() {
        let pool = migrated_pool().await;

        let refused = installed(&pool).await;

        assert!(
            matches!(refused, Err(ServiceError::NotInstalled(ref name)) if name == "Garage"),
            "{refused:?}"
        );
    }

    #[tokio::test]
    async fn an_unreadable_configuration_is_not_taken_for_an_absent_garage() {
        let pool = installed_on(3910).await;
        // A stored port outside what a socket can bind, which the repository
        // refuses to read back.
        sqlx::query("UPDATE installed_garage SET s3_port = 70000")
            .execute(&pool)
            .await
            .unwrap();

        let refused = installed(&pool).await;

        assert!(
            matches!(refused, Err(ServiceError::InvalidInput(_))),
            "{refused:?}"
        );
    }
}
