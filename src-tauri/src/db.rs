use crate::error::Result;
use crate::paths;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::str::FromStr;

const INIT_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    local_url TEXT NOT NULL UNIQUE,
    php_version TEXT NOT NULL DEFAULT '8.4',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
"#;

/// Initializes the database connection pool and runs migrations.
pub async fn init() -> Result<SqlitePool> {
    paths::ensure_dirs()?;

    let db_path = paths::database_path()?;
    let db_url = format!("sqlite:{}?mode=rwc", db_path.display());

    let options = SqliteConnectOptions::from_str(&db_url)?
        .create_if_missing(true)
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;

    sqlx::query(INIT_SQL).execute(&pool).await?;

    Ok(pool)
}
