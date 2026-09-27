//! Macro for common singleton repository operations.
//!
//! Two variants:
//! - Base: generates 5 common functions (`is_installed`, `unregister`, `update_config`,
//!   `update_package`, `should_auto_start`). Used by Garage which has extra columns.
//! - Standard: additionally generates `get_config`, `register`, and the internal Row
//!   type for services with the standard 5-column schema (version, archive_sha256,
//!   port, auto_start, installed_at). Used by Reverb and Typesense.

/// Generates repository functions for a singleton service table.
///
/// # Variants
///
/// ## Base, `singleton_repository!("table", "port_col")`
/// Generates 5 functions. `get_config` and `register` must be written manually.
///
/// ## Standard, `singleton_repository!("table", "port_col", ConfigType)`
/// Generates all 7 functions plus the internal Row struct. The `ConfigType` must have
/// public fields `version: String`, `archive_sha256: String`, `port: u16`,
/// `auto_start: bool`, `installed_at: String`.
macro_rules! singleton_repository {
    // Standard variant: generates the full repository for the 5-column schema.
    ($table:literal, $port_col:literal, $Config:ident) => {
        singleton_repository!($table, $port_col);

        /// Gets the service configuration if installed.
        pub async fn get_config(
            pool: &sqlx::SqlitePool,
        ) -> $crate::domain::services::error::Result<Option<$Config>> {
            let row: Option<SingletonRow> = sqlx::query_as(concat!(
                "SELECT version, archive_sha256, ",
                $port_col,
                ", auto_start, installed_at FROM ",
                $table,
                " WHERE id = 1"
            ))
            .fetch_optional(pool)
            .await?;
            row.map(SingletonRow::into_config).transpose()
        }

        /// Registers the service as installed.
        pub async fn register(
            pool: &sqlx::SqlitePool,
            config: &$Config,
        ) -> $crate::domain::services::error::Result<()> {
            sqlx::query(concat!(
                "INSERT OR REPLACE INTO ",
                $table,
                " (id, version, archive_sha256, ",
                $port_col,
                ", auto_start, installed_at) VALUES (1, ?, ?, ?, ?, ?)"
            ))
            .bind(&config.version)
            .bind(&config.archive_sha256)
            .bind(i64::from(config.port))
            .bind(config.auto_start)
            .bind(&config.installed_at)
            .execute(pool)
            .await?;
            Ok(())
        }

        #[derive(sqlx::FromRow)]
        struct SingletonRow {
            version: String,
            archive_sha256: String,
            #[sqlx(rename = $port_col)]
            port: i64,
            auto_start: bool,
            installed_at: String,
        }

        impl SingletonRow {
            fn into_config(self) -> $crate::domain::services::error::Result<$Config> {
                Ok($Config {
                    version: self.version,
                    archive_sha256: self.archive_sha256,
                    port: u16::try_from(self.port).map_err(|_| {
                        $crate::domain::services::error::ServiceError::InvalidInput(format!(
                            "Invalid port value in database: {}",
                            self.port
                        ))
                    })?,
                    auto_start: self.auto_start,
                    installed_at: self.installed_at,
                })
            }
        }
    };

    // Base variant: only the 5 common functions.
    ($table:literal, $port_col:literal) => {
        /// Checks if the service is installed.
        pub async fn is_installed(
            pool: &sqlx::SqlitePool,
        ) -> $crate::domain::services::error::Result<bool> {
            let exists: bool = sqlx::query_scalar(concat!(
                "SELECT EXISTS(SELECT 1 FROM ",
                $table,
                " WHERE id = 1)"
            ))
            .fetch_one(pool)
            .await?;
            Ok(exists)
        }

        /// Removes the service record from the database.
        pub async fn unregister(
            pool: &sqlx::SqlitePool,
        ) -> $crate::domain::services::error::Result<()> {
            sqlx::query(concat!("DELETE FROM ", $table, " WHERE id = 1"))
                .execute(pool)
                .await?;
            Ok(())
        }

        /// Updates the port and auto_start settings.
        pub async fn update_config(
            pool: &sqlx::SqlitePool,
            port: u16,
            auto_start: bool,
        ) -> $crate::domain::services::error::Result<()> {
            sqlx::query(concat!(
                "UPDATE ",
                $table,
                " SET ",
                $port_col,
                " = ?, auto_start = ? WHERE id = 1"
            ))
            .bind(i64::from(port))
            .bind(auto_start)
            .execute(pool)
            .await?;
            Ok(())
        }

        /// Records the version and archive checksum of a successful update.
        pub async fn update_package(
            pool: &sqlx::SqlitePool,
            version: &str,
            archive_sha256: &str,
        ) -> $crate::domain::services::error::Result<()> {
            sqlx::query(concat!(
                "UPDATE ",
                $table,
                " SET version = ?, archive_sha256 = ? WHERE id = 1"
            ))
            .bind(version)
            .bind(archive_sha256)
            .execute(pool)
            .await?;
            Ok(())
        }

        /// Gets the auto_start setting.
        pub async fn should_auto_start(
            pool: &sqlx::SqlitePool,
        ) -> $crate::domain::services::error::Result<bool> {
            let auto_start: Option<bool> =
                sqlx::query_scalar(concat!("SELECT auto_start FROM ", $table, " WHERE id = 1"))
                    .fetch_optional(pool)
                    .await?;
            Ok(auto_start.unwrap_or(false))
        }
    };
}

pub(crate) use singleton_repository;
