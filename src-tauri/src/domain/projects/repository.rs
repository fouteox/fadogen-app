//! Project and WatchedDirectory repository implementations.

use super::error::ProjectError;
use super::model::VERSION_DEFAULT;
use super::model::{CreateProjectRequest, Project, WatchedDirectory};

type Result<T> = super::error::Result<T>;
use sqlx::SqlitePool;
use uuid::Uuid;

// ============================================================================
// PROJECT REPOSITORY
// ============================================================================

/// SQLite-backed persistence for [`Project`].
#[derive(Clone)]
pub struct SqliteProjectRepository {
    pool: SqlitePool,
}

impl SqliteProjectRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Gets all projects.
    pub async fn get_all(&self) -> Result<Vec<Project>> {
        let projects = sqlx::query_as::<_, Project>("SELECT * FROM projects ORDER BY name")
            .fetch_all(&self.pool)
            .await?;
        Ok(projects)
    }

    /// Gets a project by ID.
    pub async fn get_by_id(&self, id: &str) -> Result<Project> {
        let project = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| ProjectError::NotFound(id.to_string()))?;
        Ok(project)
    }

    /// Gets a project by path.
    pub async fn get_by_path(&self, path: &str) -> Result<Option<Project>> {
        let project = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE path = ?")
            .bind(path)
            .fetch_optional(&self.pool)
            .await?;
        Ok(project)
    }

    /// Gets projects by watched directory ID.
    pub async fn get_by_watched_directory(&self, watched_dir_id: &str) -> Result<Vec<Project>> {
        let projects = sqlx::query_as::<_, Project>(
            "SELECT * FROM projects WHERE watched_directory_id = ? ORDER BY name",
        )
        .bind(watched_dir_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(projects)
    }

    /// Checks if a local URL is already used.
    pub async fn local_url_exists(&self, local_url: &str) -> Result<bool> {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM projects WHERE local_url = ?)")
                .bind(local_url)
                .fetch_one(&self.pool)
                .await?;
        Ok(exists)
    }

    /// Creates a new project.
    pub async fn create(
        &self,
        request: CreateProjectRequest,
        local_url: &str,
        php_version: &str,
    ) -> Result<Project> {
        let id = Uuid::new_v4().to_string();
        let now = crate::infra::now_rfc3339();

        sqlx::query(
            r#"INSERT INTO projects
               (id, path, name, local_url, php_version, watched_directory_id, created_at, updated_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?)"#,
        )
        .bind(&id)
        .bind(&request.path)
        .bind(&request.name)
        .bind(local_url)
        .bind(php_version)
        .bind(&request.watched_directory_id)
        .bind(&now)
        .bind(&now)
        .execute(&self.pool)
        .await?;

        Ok(Project {
            id,
            path: request.path,
            name: request.name,
            local_url: local_url.to_string(),
            php_version: php_version.to_string(),
            watched_directory_id: request.watched_directory_id,
            sharing_password: None,
            sharing_password_hash: None,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    /// Updates a project's PHP version.
    pub async fn update_php_version(&self, id: &str, php_version: &str) -> Result<()> {
        let now = crate::infra::now_rfc3339();

        sqlx::query("UPDATE projects SET php_version = ?, updated_at = ? WHERE id = ?")
            .bind(php_version)
            .bind(&now)
            .bind(id)
            .execute(&self.pool)
            .await?;

        Ok(())
    }

    /// Gets distinct PHP versions used by projects.
    pub async fn get_distinct_php_versions(&self) -> Result<Vec<String>> {
        let versions: Vec<String> = sqlx::query_scalar("SELECT DISTINCT php_version FROM projects")
            .fetch_all(&self.pool)
            .await?;
        Ok(versions)
    }

    /// Gets all projects using a specific PHP version.
    pub async fn get_projects_by_php_version(&self, version: &str) -> Result<Vec<Project>> {
        let projects = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE php_version = ?")
            .bind(version)
            .fetch_all(&self.pool)
            .await?;
        Ok(projects)
    }

    /// Resets all projects using a specific PHP version to "default".
    pub async fn reset_projects_php_version(&self, version: &str) -> Result<u64> {
        let now = crate::infra::now_rfc3339();
        let result = sqlx::query(
            "UPDATE projects SET php_version = ?, updated_at = ? WHERE php_version = ?",
        )
        .bind(VERSION_DEFAULT)
        .bind(&now)
        .bind(version)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    /// Gets all projects using a specific tool version (dispatches by tool name).
    pub async fn get_projects_by_tool_version(
        &self,
        tool: &str,
        version: &str,
    ) -> Result<Vec<Project>> {
        match tool {
            "php" => self.get_projects_by_php_version(version).await,
            _ => Ok(vec![]),
        }
    }

    /// Resets all projects using a specific tool version to "default".
    pub async fn reset_projects_tool_version(&self, tool: &str, version: &str) -> Result<u64> {
        match tool {
            "php" => self.reset_projects_php_version(version).await,
            _ => Ok(0),
        }
    }

    /// Updates the sharing password for a project.
    pub async fn update_sharing_password(
        &self,
        id: &str,
        password: Option<&str>,
        hash: Option<&str>,
    ) -> Result<()> {
        let now = crate::infra::now_rfc3339();
        sqlx::query(
            "UPDATE projects SET sharing_password = ?, sharing_password_hash = ?, updated_at = ? WHERE id = ?",
        )
        .bind(password)
        .bind(hash)
        .bind(&now)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Deletes a project by ID.
    pub async fn delete(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

// ============================================================================
// WATCHED DIRECTORY REPOSITORY
// ============================================================================

/// SQLite-backed persistence for [`WatchedDirectory`].
#[derive(Clone)]
pub struct SqliteWatchedDirectoryRepository {
    pool: SqlitePool,
}

impl SqliteWatchedDirectoryRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Gets all watched directories.
    pub async fn get_all(&self) -> Result<Vec<WatchedDirectory>> {
        let dirs = sqlx::query_as::<_, WatchedDirectory>(
            "SELECT * FROM watched_directories ORDER BY path",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(dirs)
    }

    /// Gets a watched directory by ID.
    pub async fn get_by_id(&self, id: &str) -> Result<Option<WatchedDirectory>> {
        let dir =
            sqlx::query_as::<_, WatchedDirectory>("SELECT * FROM watched_directories WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(dir)
    }

    /// Gets a watched directory by path.
    pub async fn get_by_path(&self, path: &str) -> Result<Option<WatchedDirectory>> {
        let dir = sqlx::query_as::<_, WatchedDirectory>(
            "SELECT * FROM watched_directories WHERE path = ?",
        )
        .bind(path)
        .fetch_optional(&self.pool)
        .await?;
        Ok(dir)
    }

    /// Creates a new watched directory.
    pub async fn create(&self, path: &str) -> Result<WatchedDirectory> {
        let id = Uuid::new_v4().to_string();
        let now = crate::infra::now_rfc3339();

        sqlx::query("INSERT INTO watched_directories (id, path, created_at) VALUES (?, ?, ?)")
            .bind(&id)
            .bind(path)
            .bind(&now)
            .execute(&self.pool)
            .await?;

        Ok(WatchedDirectory {
            id,
            path: path.to_string(),
            created_at: now,
        })
    }

    /// Deletes a watched directory by ID.
    /// Projects are deleted via ON DELETE CASCADE.
    pub async fn delete(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM watched_directories WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
