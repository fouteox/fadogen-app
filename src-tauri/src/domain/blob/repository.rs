//! Database operations for user blob storage.

use sqlx::SqlitePool;

use crate::domain::identity::error::{IdentityError, Result};

/// Checks if a user blob exists in the database.
pub async fn exists(pool: &SqlitePool) -> Result<bool> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM user_blob WHERE id = 1)")
        .fetch_one(pool)
        .await?;
    Ok(exists)
}

/// Reads the encrypted blob bytes from the database.
pub async fn get_encrypted(pool: &SqlitePool) -> Result<Vec<u8>> {
    sqlx::query_scalar("SELECT encrypted_data FROM user_blob WHERE id = 1")
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| IdentityError::Blob("User blob does not exist".into()))
}

/// Inserts or replaces the encrypted blob in the database.
/// Accepts any sqlx executor (`&SqlitePool` or `&mut Transaction`).
pub async fn upsert<'e, E>(executor: E, encrypted: &[u8], now: &str) -> Result<()>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    sqlx::query(
        "INSERT OR REPLACE INTO user_blob (id, encrypted_data, created_at, updated_at) VALUES (1, ?, ?, ?)",
    )
    .bind(encrypted)
    .bind(now)
    .bind(now)
    .execute(executor)
    .await?;
    Ok(())
}

/// Updates only the encrypted data and timestamp.
pub async fn update(pool: &SqlitePool, encrypted: &[u8], now: &str) -> Result<()> {
    sqlx::query("UPDATE user_blob SET encrypted_data = ?, updated_at = ? WHERE id = 1")
        .bind(encrypted)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}
