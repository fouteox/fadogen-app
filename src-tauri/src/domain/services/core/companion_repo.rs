//! Macro for common companion tool repository operations (Composer, etc.).
//!
//! Generates `get_installed_{tool}_version` and `set_{tool}_version` functions.

/// Generates repository functions for a companion tool table.
///
/// The table must have columns: `id` (always 1), `version`, `installed_at`.
///
/// # Usage
/// ```ignore
/// companion_repo!(composer, "installed_composer");
/// ```
macro_rules! companion_repo {
    ($tool:ident, $table:literal) => {
        paste::paste! {
            pub async fn [<get_installed_ $tool _version>](
                pool: &sqlx::SqlitePool,
            ) -> $crate::domain::services::error::Result<Option<String>> {
                let version: Option<String> = sqlx::query_scalar(
                    concat!("SELECT version FROM ", $table, " WHERE id = 1")
                )
                .fetch_optional(pool)
                .await?;
                Ok(version)
            }

            pub async fn [<set_ $tool _version>](
                pool: &sqlx::SqlitePool,
                version: &str,
            ) -> $crate::domain::services::error::Result<()> {
                let now = $crate::infra::now_rfc3339();
                sqlx::query(concat!(
                    "INSERT OR REPLACE INTO ", $table,
                    " (id, version, installed_at) VALUES (1, ?, ?)"
                ))
                .bind(version)
                .bind(now)
                .execute(pool)
                .await?;
                Ok(())
            }
        }
    };
}

pub(crate) use companion_repo;
