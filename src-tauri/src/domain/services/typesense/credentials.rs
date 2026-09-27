//! The block of variables the Typesense page offers to copy into a
//! project's `.env`.

use super::{SERVICE, repository};
use crate::domain::projects::generation::typesense_env_values;
use crate::domain::services::core::ServiceCredentials;
use crate::domain::services::error::{Result, ServiceError};
use sqlx::SqlitePool;

/// The block for a Typesense listening on `port`: the keys the generation
/// writes to address it through Scout, without the project's choice of
/// indexing through its queue.
pub fn for_port(port: u16) -> ServiceCredentials {
    ServiceCredentials::from_env_values(typesense_env_values(port))
}

/// The block for the installed Typesense, on the port its configuration
/// holds.
///
/// A configuration that cannot be read is an error of its own, never taken
/// for an absent Typesense: the generation falls back to the default port in
/// both cases, where the page must not offer an address nothing may listen
/// on.
pub async fn installed(pool: &SqlitePool) -> Result<ServiceCredentials> {
    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| ServiceError::NotInstalled(SERVICE.display_name().into()))?;
    Ok(for_port(config.port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::services::mode::env_services::{Dialect, derive_services};
    use crate::domain::services::typesense::model::TypesenseConfig;

    async fn migrated_pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        pool
    }

    async fn installed_on(port: u16) -> SqlitePool {
        let pool = migrated_pool().await;
        repository::register(
            &pool,
            &TypesenseConfig {
                version: "30.1".into(),
                archive_sha256: "a".repeat(64),
                port,
                auto_start: false,
                installed_at: "2026-09-22T00:00:00Z".into(),
            },
        )
        .await
        .unwrap();
        pool
    }

    #[test]
    fn the_container_mode_takes_a_pasted_block_for_the_typesense_of_fadogen() {
        let block = for_port(8109);

        let shared = derive_services(&block.env_string, Dialect::Laravel).shared;

        assert!(shared.uses_fadogen_typesense(), "{}", block.env_string);
    }

    #[tokio::test]
    async fn the_block_addresses_the_port_the_installed_typesense_listens_on() {
        let pool = installed_on(8109).await;

        let block = installed(&pool)
            .await
            .expect("an installed Typesense has a block");

        assert_eq!(block.env_string, for_port(8109).env_string);
    }

    #[tokio::test]
    async fn an_absent_typesense_has_no_block() {
        let pool = migrated_pool().await;

        let refused = installed(&pool).await;

        assert!(
            matches!(refused, Err(ServiceError::NotInstalled(ref name)) if name == "Typesense"),
            "{refused:?}"
        );
    }

    #[tokio::test]
    async fn an_unreadable_configuration_is_not_taken_for_an_absent_typesense() {
        let pool = installed_on(8109).await;
        // A stored port outside what a socket can bind, which the repository
        // refuses to read back.
        sqlx::query("UPDATE installed_typesense SET port = 70000")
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
