//! SQLite connection pool initialization and migrations.

use crate::domain::projects::Project;
use crate::error::{AppError, Result};
use crate::infrastructure::paths;
use crate::shared::constants::settings as keys;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::collections::HashSet;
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
    php_version TEXT NOT NULL DEFAULT 'default',
    node_version TEXT NOT NULL DEFAULT 'default',
    watched_directory_id TEXT REFERENCES watched_directories(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS installed_php_versions (
    version TEXT PRIMARY KEY,
    installed_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS installed_composer (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version TEXT NOT NULL,
    installed_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS installed_node_versions (
    major TEXT PRIMARY KEY,
    minor TEXT NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0,
    installed_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS installed_bun (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version TEXT NOT NULL,
    installed_at TEXT NOT NULL
);

INSERT OR IGNORE INTO settings (key, value) VALUES ('node_default_version', NULL);
INSERT OR IGNORE INTO settings (key, value) VALUES ('onboarding_completed', 'false');
INSERT OR IGNORE INTO settings (key, value) VALUES ('theme', 'system');
INSERT OR IGNORE INTO settings (key, value) VALUES ('sidebar_expanded', 'true');

CREATE TABLE IF NOT EXISTS blob_metadata (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    sync_status TEXT NOT NULL DEFAULT 'local_only',
    sync_url TEXT,
    last_sync_at INTEGER,
    etag TEXT
);

INSERT OR IGNORE INTO blob_metadata (id) VALUES (1);

CREATE TABLE IF NOT EXISTS teams (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT,
    sync_url TEXT UNIQUE,
    sync_status TEXT,
    last_sync_at INTEGER,
    etag TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_teams_sync_url ON teams(sync_url);

CREATE TABLE IF NOT EXISTS integrations (
    id TEXT PRIMARY KEY,
    team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    provider TEXT NOT NULL,
    name TEXT NOT NULL,
    token TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_integrations_team_id ON integrations(team_id);

CREATE TABLE IF NOT EXISTS servers (
    id TEXT PRIMARY KEY,
    team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    provider TEXT NOT NULL,
    ip TEXT NOT NULL,
    integration_id TEXT REFERENCES integrations(id),
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_servers_team_id ON servers(team_id);

CREATE TABLE IF NOT EXISTS installed_services (
    id TEXT PRIMARY KEY,
    service_type TEXT NOT NULL,
    major TEXT NOT NULL,
    minor TEXT NOT NULL,
    port INTEGER NOT NULL,
    auto_start INTEGER NOT NULL DEFAULT 1,
    installed_at TEXT NOT NULL,
    UNIQUE(service_type, major)
);

CREATE INDEX IF NOT EXISTS idx_services_type ON installed_services(service_type);
CREATE INDEX IF NOT EXISTS idx_services_auto_start ON installed_services(auto_start);

CREATE TABLE IF NOT EXISTS installed_reverb (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version TEXT NOT NULL,
    port INTEGER NOT NULL DEFAULT 8080,
    auto_start INTEGER NOT NULL DEFAULT 1,
    installed_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS installed_garage (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version TEXT NOT NULL,
    s3_port INTEGER NOT NULL DEFAULT 3900,
    auto_start INTEGER NOT NULL DEFAULT 1,
    is_initialized INTEGER NOT NULL DEFAULT 0,
    rpc_secret TEXT NOT NULL,
    installed_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS installed_typesense (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version TEXT NOT NULL,
    port INTEGER NOT NULL DEFAULT 8108,
    auto_start INTEGER NOT NULL DEFAULT 1,
    installed_at TEXT NOT NULL
);
"#;

/// Migration to add watched_directory_id column to existing projects table
const MIGRATION_ADD_WATCHED_DIR_ID: &str = r#"
ALTER TABLE projects ADD COLUMN watched_directory_id TEXT REFERENCES watched_directories(id) ON DELETE CASCADE;
"#;

/// Migration to add node_version column to existing projects table
const MIGRATION_ADD_NODE_VERSION: &str = r#"
ALTER TABLE projects ADD COLUMN node_version TEXT NOT NULL DEFAULT 'default';
"#;

/// Migration to add sharing password columns to existing projects table
const MIGRATION_ADD_SHARING_PASSWORD: &str = r#"
ALTER TABLE projects ADD COLUMN sharing_password TEXT;
"#;

const MIGRATION_ADD_SHARING_PASSWORD_HASH: &str = r#"
ALTER TABLE projects ADD COLUMN sharing_password_hash TEXT;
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

    // Run migrations for existing databases
    run_migrations(&pool).await?;

    Ok(pool)
}

/// Checks whether a column exists in a table.
async fn has_column(pool: &SqlitePool, table: &str, column: &str) -> Result<bool> {
    let query = format!(
        "SELECT name FROM pragma_table_info('{}') WHERE name = ?",
        table
    );
    let rows: Vec<(String,)> = sqlx::query_as(&query)
        .bind(column)
        .fetch_all(pool)
        .await?;
    Ok(!rows.is_empty())
}

/// Runs migrations for existing databases.
async fn run_migrations(pool: &SqlitePool) -> Result<()> {
    if !has_column(pool, "projects", "watched_directory_id").await? {
        sqlx::query(MIGRATION_ADD_WATCHED_DIR_ID)
            .execute(pool)
            .await?;
    }

    if !has_column(pool, "projects", "node_version").await? {
        sqlx::query(MIGRATION_ADD_NODE_VERSION)
            .execute(pool)
            .await?;
    }

    if !has_column(pool, "projects", "sharing_password").await? {
        sqlx::query(MIGRATION_ADD_SHARING_PASSWORD)
            .execute(pool)
            .await?;
    }

    if !has_column(pool, "projects", "sharing_password_hash").await? {
        sqlx::query(MIGRATION_ADD_SHARING_PASSWORD_HASH)
            .execute(pool)
            .await?;
    }

    Ok(())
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

/// Gets all projects using a specific PHP version.
pub async fn get_projects_by_php_version(pool: &SqlitePool, version: &str) -> Result<Vec<Project>> {
    let projects = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE php_version = ?")
        .bind(version)
        .fetch_all(pool)
        .await?;
    Ok(projects)
}

/// Gets all projects using a specific Node.js version.
pub async fn get_projects_by_node_version(pool: &SqlitePool, version: &str) -> Result<Vec<Project>> {
    let projects = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE node_version = ?")
        .bind(version)
        .fetch_all(pool)
        .await?;
    Ok(projects)
}

/// Sets the default PHP version in settings.
pub async fn set_default_php_version(pool: &SqlitePool, version: &str) -> Result<()> {
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")
        .bind(keys::PHP_DEFAULT_VERSION)
        .bind(version)
        .execute(pool)
        .await?;
    Ok(())
}

/// Gets the default PHP version from settings.
pub async fn get_default_php_version(pool: &SqlitePool) -> Result<String> {
    let version: String =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(keys::PHP_DEFAULT_VERSION)
            .fetch_one(pool)
            .await?;
    Ok(version)
}

/// Gets distinct PHP versions used by projects.
pub async fn get_distinct_php_versions(pool: &SqlitePool) -> Result<Vec<String>> {
    let versions: Vec<(String,)> =
        sqlx::query_as("SELECT DISTINCT php_version FROM projects")
            .fetch_all(pool)
            .await?;
    Ok(versions.into_iter().map(|(v,)| v).collect())
}

/// Gets all PHP versions needed for FPM: project versions (with "default" resolved) + default version.
pub async fn get_php_versions_for_fpm(pool: &SqlitePool) -> Result<Vec<String>> {
    let default_version = get_default_php_version(pool).await?;
    let project_versions = get_distinct_php_versions(pool).await?;

    let mut versions: HashSet<String> = project_versions
        .into_iter()
        .map(|v| if v == "default" { default_version.clone() } else { v })
        .collect();

    versions.insert(default_version);

    let mut result: Vec<String> = versions.into_iter().collect();
    result.sort();
    Ok(result)
}

// ============================================================================
// INSTALLED PHP VERSIONS
// ============================================================================

/// Registers an installed PHP version.
pub async fn register_php_version(pool: &SqlitePool, version: &str) -> Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query("INSERT OR REPLACE INTO installed_php_versions (version, installed_at) VALUES (?, ?)")
        .bind(version)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

/// Removes an installed PHP version from the database.
pub async fn unregister_php_version(pool: &SqlitePool, version: &str) -> Result<()> {
    sqlx::query("DELETE FROM installed_php_versions WHERE version = ?")
        .bind(version)
        .execute(pool)
        .await?;
    Ok(())
}

/// Gets all installed PHP versions.
pub async fn get_installed_php_versions(pool: &SqlitePool) -> Result<Vec<String>> {
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT version FROM installed_php_versions ORDER BY version")
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().map(|(v,)| v).collect())
}

/// Checks if a PHP version is installed.
pub async fn is_php_version_installed(pool: &SqlitePool, version: &str) -> Result<bool> {
    let count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM installed_php_versions WHERE version = ?")
            .bind(version)
            .fetch_one(pool)
            .await?;
    Ok(count.0 > 0)
}

// ============================================================================
// INSTALLED COMPOSER
// ============================================================================

/// Gets the installed Composer version, if any.
pub async fn get_installed_composer_version(pool: &SqlitePool) -> Result<Option<String>> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT version FROM installed_composer WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(v,)| v))
}

/// Registers/updates the installed Composer version.
pub async fn set_composer_version(pool: &SqlitePool, version: &str) -> Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT OR REPLACE INTO installed_composer (id, version, installed_at) VALUES (1, ?, ?)",
    )
    .bind(version)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Removes the installed Composer record.
pub async fn remove_composer_version(pool: &SqlitePool) -> Result<()> {
    sqlx::query("DELETE FROM installed_composer WHERE id = 1")
        .execute(pool)
        .await?;
    Ok(())
}

// ============================================================================
// INSTALLED NODE VERSIONS
// ============================================================================

/// Registers an installed Node.js version.
pub async fn register_node_version(
    pool: &SqlitePool,
    major: &str,
    minor: &str,
    is_default: bool,
) -> Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT OR REPLACE INTO installed_node_versions (major, minor, is_default, installed_at) VALUES (?, ?, ?, ?)",
    )
    .bind(major)
    .bind(minor)
    .bind(is_default)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Removes an installed Node.js version from the database.
pub async fn unregister_node_version(pool: &SqlitePool, major: &str) -> Result<()> {
    sqlx::query("DELETE FROM installed_node_versions WHERE major = ?")
        .bind(major)
        .execute(pool)
        .await?;
    Ok(())
}

/// Gets all installed Node.js versions.
pub async fn get_installed_node_versions(pool: &SqlitePool) -> Result<Vec<(String, String)>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT major, minor FROM installed_node_versions ORDER BY major DESC")
            .fetch_all(pool)
            .await?;
    Ok(rows)
}

/// Checks if a Node.js version is installed.
pub async fn is_node_version_installed(pool: &SqlitePool, major: &str) -> Result<bool> {
    let count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM installed_node_versions WHERE major = ?")
            .bind(major)
            .fetch_one(pool)
            .await?;
    Ok(count.0 > 0)
}

/// Gets the default Node.js version from settings.
pub async fn get_default_node_version(pool: &SqlitePool) -> Result<Option<String>> {
    let version: Option<String> =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = 'node_default_version'")
            .fetch_optional(pool)
            .await?
            .flatten();
    Ok(version)
}

/// Sets the default Node.js version in settings.
pub async fn set_default_node_version(pool: &SqlitePool, major: &str) -> Result<()> {
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")
        .bind(keys::NODE_DEFAULT_VERSION)
        .bind(major)
        .execute(pool)
        .await?;
    Ok(())
}

// ============================================================================
// INSTALLED BUN
// ============================================================================

/// Gets the installed Bun version, if any.
pub async fn get_installed_bun_version(pool: &SqlitePool) -> Result<Option<String>> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT version FROM installed_bun WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(v,)| v))
}

/// Registers/updates the installed Bun version.
pub async fn set_bun_version(pool: &SqlitePool, version: &str) -> Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT OR REPLACE INTO installed_bun (id, version, installed_at) VALUES (1, ?, ?)",
    )
    .bind(version)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Removes the installed Bun record.
pub async fn remove_bun_version(pool: &SqlitePool) -> Result<()> {
    sqlx::query("DELETE FROM installed_bun WHERE id = 1")
        .execute(pool)
        .await?;
    Ok(())
}

// ============================================================================
// PROJECT SHARING PASSWORD
// ============================================================================

/// Updates the sharing password for a project.
pub async fn update_sharing_password(
    pool: &SqlitePool,
    project_id: &str,
    password: Option<&str>,
    hash: Option<&str>,
) -> Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query(
        "UPDATE projects SET sharing_password = ?, sharing_password_hash = ?, updated_at = ? WHERE id = ?",
    )
    .bind(password)
    .bind(hash)
    .bind(&now)
    .bind(project_id)
    .execute(pool)
    .await?;
    Ok(())
}

// ============================================================================
// PROJECT RESET HELPERS
// ============================================================================

/// Resets all projects using a specific PHP version to "default".
pub async fn reset_projects_php_version(pool: &SqlitePool, version: &str) -> Result<u64> {
    let now = chrono::Utc::now().to_rfc3339();

    let result = sqlx::query("UPDATE projects SET php_version = 'default', updated_at = ? WHERE php_version = ?")
        .bind(&now)
        .bind(version)
        .execute(pool)
        .await?;

    Ok(result.rows_affected())
}

/// Resets all projects using a specific Node.js version to "default".
pub async fn reset_projects_node_version(pool: &SqlitePool, version: &str) -> Result<u64> {
    let now = chrono::Utc::now().to_rfc3339();

    let result = sqlx::query("UPDATE projects SET node_version = 'default', updated_at = ? WHERE node_version = ?")
        .bind(&now)
        .bind(version)
        .execute(pool)
        .await?;

    Ok(result.rows_affected())
}
