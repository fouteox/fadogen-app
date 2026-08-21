//! SQLite connection pool initialization.

use crate::infra::error::Result;
use crate::infra::paths;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::str::FromStr;
use std::time::Duration;

/// Returns the current UTC timestamp in RFC 3339 format.
pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// Initializes the database connection pool and runs migrations.
pub async fn init() -> Result<SqlitePool> {
    paths::ensure_dirs()?;

    let db_path = paths::database_path()?;
    let db_url = format!("sqlite:{}?mode=rwc", db_path.display());

    let options = SqliteConnectOptions::from_str(&db_url)?
        .create_if_missing(true)
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        // Wait for a contended write lock instead of failing immediately with
        // SQLITE_BUSY; WAL allows concurrent readers but still serializes writers.
        .busy_timeout(Duration::from_secs(5))
        .foreign_keys(true);

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(options)
        .await?;

    sqlx::migrate!().run(&pool).await?;

    Ok(pool)
}
