//! Shared macro for versioned runtime repositories (PHP, Node).

/// Generates common repository functions for a versioned runtime.
///
/// Produces: `get_default_{tool}_version`, `set_default_{tool}_version`,
/// `unregister_{tool}_version`, `is_{tool}_version_installed`.
macro_rules! version_repo_common {
    ($tool:ident, $display:literal, $setting_key:expr, $table:literal, $key_col:literal) => {
        paste::paste! {
            pub async fn [<get_default_ $tool _version>](
                pool: &sqlx::SqlitePool,
            ) -> crate::domain::services::error::Result<String> {
                crate::domain::settings::repository::get_setting(pool, $setting_key)
                    .await?
                    .ok_or_else(|| {
                        crate::domain::services::error::ServiceError::InvalidInput(
                            concat!($display, " default version not set").into(),
                        )
                    })
            }

            pub async fn [<set_default_ $tool _version>](
                pool: &sqlx::SqlitePool,
                version: &str,
            ) -> crate::domain::services::error::Result<()> {
                Ok(crate::domain::settings::repository::set_setting(pool, $setting_key, version).await?)
            }

            pub async fn [<unregister_ $tool _version>](
                pool: &sqlx::SqlitePool,
                version: &str,
            ) -> crate::domain::services::error::Result<()> {
                sqlx::query(concat!("DELETE FROM ", $table, " WHERE ", $key_col, " = ?"))
                    .bind(version)
                    .execute(pool)
                    .await?;
                Ok(())
            }

            pub async fn [<is_ $tool _version_installed>](
                pool: &sqlx::SqlitePool,
                version: &str,
            ) -> crate::domain::services::error::Result<bool> {
                let exists: bool = sqlx::query_scalar(concat!(
                    "SELECT EXISTS(SELECT 1 FROM ",
                    $table,
                    " WHERE ",
                    $key_col,
                    " = ?)"
                ))
                .bind(version)
                .fetch_one(pool)
                .await?;
                Ok(exists)
            }
        }
    };
}

pub(crate) use version_repo_common;
