use crate::error::{AppError, Result};
use crate::models::Project;
use crate::paths;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::str::FromStr;

const INIT_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS watched_directories (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    local_url TEXT NOT NULL UNIQUE,
    php_version TEXT NOT NULL DEFAULT '8.4',
    watched_directory_id TEXT REFERENCES watched_directories(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

INSERT OR IGNORE INTO settings (key, value) VALUES ('php_default_version', '8.4');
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

// ============================================================================
// SHARED QUERY HELPERS
// ============================================================================

/// Gets a project by ID.
pub async fn get_project_by_id(pool: &SqlitePool, id: &str) -> Result<Project> {
    sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::ProjectNotFound(id.to_string()))
}

/// Gets all projects.
pub async fn get_all_projects(pool: &SqlitePool) -> Result<Vec<Project>> {
    let projects = sqlx::query_as::<_, Project>("SELECT * FROM projects ORDER BY name")
        .fetch_all(pool)
        .await?;
    Ok(projects)
}

/// Gets the default PHP version from settings.
pub async fn get_default_php_version(pool: &SqlitePool) -> Result<String> {
    let version: String =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = 'php_default_version'")
            .fetch_one(pool)
            .await?;
    Ok(version)
}
