//! Blob metadata repository - database operations for sync tracking.

use sqlx::SqlitePool;

use crate::error::Result;

use super::metadata::{BlobMetadata, BlobSyncUpdate, SyncStatus};

/// Gets blob sync metadata from the database.
pub async fn get_blob_metadata(pool: &SqlitePool) -> Result<BlobMetadata> {
    let row: BlobMetadataRow = sqlx::query_as(
        "SELECT sync_status, sync_url, last_sync_at, etag FROM blob_metadata WHERE id = 1",
    )
    .fetch_one(pool)
    .await?;

    Ok(BlobMetadata {
        sync_status: SyncStatus::from_str(&row.sync_status),
        sync_url: row.sync_url,
        last_sync_at: row.last_sync_at,
        etag: row.etag,
    })
}

#[derive(sqlx::FromRow)]
struct BlobMetadataRow {
    sync_status: String,
    sync_url: Option<String>,
    last_sync_at: Option<i64>,
    etag: Option<String>,
}

/// Sets the blob sync URL and resets sync status to LocalOnly.
pub async fn set_blob_sync_url(pool: &SqlitePool, url: Option<&str>) -> Result<BlobMetadata> {
    sqlx::query(
        "UPDATE blob_metadata SET sync_url = ?, sync_status = ?, last_sync_at = NULL, etag = NULL WHERE id = 1",
    )
    .bind(url)
    .bind(SyncStatus::LocalOnly.as_str())
    .execute(pool)
    .await?;

    get_blob_metadata(pool).await
}

/// Updates blob sync metadata after a successful sync.
pub async fn update_blob_sync_metadata(
    pool: &SqlitePool,
    update: BlobSyncUpdate,
) -> Result<BlobMetadata> {
    let now = update
        .last_sync_at
        .unwrap_or_else(|| chrono::Utc::now().timestamp());

    sqlx::query(
        "UPDATE blob_metadata SET sync_status = ?, last_sync_at = ?, etag = ? WHERE id = 1",
    )
    .bind(SyncStatus::Synced.as_str())
    .bind(now)
    .bind(update.etag.as_deref())
    .execute(pool)
    .await?;

    get_blob_metadata(pool).await
}
