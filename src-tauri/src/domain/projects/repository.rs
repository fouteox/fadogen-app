//! Project and WatchedDirectory repository implementations.

use super::model::{CreateProjectRequest, Project, WatchedDirectory};
use crate::error::{AppError, Result};
use chrono::Utc;
use sqlx::SqlitePool;
use uuid::Uuid;

// ============================================================================
// PROJECT REPOSITORY
// ============================================================================

/// Repository trait for Project persistence.
pub trait ProjectRepository: Send + Sync {
    /// Gets all projects.
    async fn get_all(&self) -> Result<Vec<Project>>;

    /// Gets a project by ID.
    async fn get_by_id(&self, id: &str) -> Result<Project>;

    /// Gets a project by path.
    async fn get_by_path(&self, path: &str) -> Result<Option<Project>>;

    /// Gets projects by watched directory ID.
    async fn get_by_watched_directory(&self, watched_dir_id: &str) -> Result<Vec<Project>>;

    /// Checks if a local URL is already used.
    async fn local_url_exists(&self, local_url: &str) -> Result<bool>;

    /// Creates a new project.
    async fn create(&self, request: CreateProjectRequest, local_url: &str, php_version: &str, node_version: &str) -> Result<Project>;

    /// Updates a project's PHP version.
    async fn update_php_version(&self, id: &str, php_version: &str) -> Result<()>;

    /// Updates a project's Node.js version.
    async fn update_node_version(&self, id: &str, node_version: &str) -> Result<()>;

    /// Gets distinct PHP versions used by projects.
    async fn get_distinct_php_versions(&self) -> Result<Vec<String>>;

    /// Gets all projects using a specific PHP version.
    async fn get_projects_by_php_version(&self, version: &str) -> Result<Vec<Project>>;

    /// Gets all projects using a specific Node.js version.
    async fn get_projects_by_node_version(&self, version: &str) -> Result<Vec<Project>>;

    /// Resets all projects using a specific PHP version to "default".
    async fn reset_projects_php_version(&self, version: &str) -> Result<u64>;

    /// Resets all projects using a specific Node.js version to "default".
    async fn reset_projects_node_version(&self, version: &str) -> Result<u64>;

    /// Updates the sharing password for a project.
    async fn update_sharing_password(&self, id: &str, password: Option<&str>, hash: Option<&str>) -> Result<()>;

    /// Deletes a project by ID.
    async fn delete(&self, id: &str) -> Result<()>;
}

/// SQLite implementation of ProjectRepository.
#[derive(Clone)]
pub struct SqliteProjectRepository {
    pool: SqlitePool,
}

impl SqliteProjectRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

impl ProjectRepository for SqliteProjectRepository {
    async fn get_all(&self) -> Result<Vec<Project>> {
        let projects = sqlx::query_as::<_, Project>("SELECT * FROM projects ORDER BY name")
            .fetch_all(&self.pool)
            .await?;
        Ok(projects)
    }

    async fn get_by_id(&self, id: &str) -> Result<Project> {
        let project = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| AppError::ProjectNotFound(id.to_string()))?;
        Ok(project)
    }

    async fn get_by_path(&self, path: &str) -> Result<Option<Project>> {
        let project = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE path = ?")
            .bind(path)
            .fetch_optional(&self.pool)
            .await?;
        Ok(project)
    }

    async fn get_by_watched_directory(&self, watched_dir_id: &str) -> Result<Vec<Project>> {
        let projects = sqlx::query_as::<_, Project>(
            "SELECT * FROM projects WHERE watched_directory_id = ? ORDER BY name",
        )
        .bind(watched_dir_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(projects)
    }

    async fn local_url_exists(&self, local_url: &str) -> Result<bool> {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM projects WHERE local_url = ?)")
                .bind(local_url)
                .fetch_one(&self.pool)
                .await?;
        Ok(exists)
    }

    async fn create(&self, request: CreateProjectRequest, local_url: &str, php_version: &str, node_version: &str) -> Result<Project> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();

        sqlx::query(
            r#"INSERT INTO projects
               (id, path, name, local_url, php_version, node_version, watched_directory_id, created_at, updated_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
        )
        .bind(&id)
        .bind(&request.path)
        .bind(&request.name)
        .bind(local_url)
        .bind(php_version)
        .bind(node_version)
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
            node_version: node_version.to_string(),
            watched_directory_id: request.watched_directory_id,
            sharing_password: None,
            sharing_password_hash: None,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    async fn update_php_version(&self, id: &str, php_version: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();

        sqlx::query("UPDATE projects SET php_version = ?, updated_at = ? WHERE id = ?")
            .bind(php_version)
            .bind(&now)
            .bind(id)
            .execute(&self.pool)
            .await?;

        Ok(())
    }

    async fn update_node_version(&self, id: &str, node_version: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();

        sqlx::query("UPDATE projects SET node_version = ?, updated_at = ? WHERE id = ?")
            .bind(node_version)
            .bind(&now)
            .bind(id)
            .execute(&self.pool)
            .await?;

        Ok(())
    }

    async fn get_distinct_php_versions(&self) -> Result<Vec<String>> {
        let versions: Vec<String> =
            sqlx::query_scalar("SELECT DISTINCT php_version FROM projects")
                .fetch_all(&self.pool)
                .await?;
        Ok(versions)
    }

    async fn get_projects_by_php_version(&self, version: &str) -> Result<Vec<Project>> {
        let projects = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE php_version = ?")
            .bind(version)
            .fetch_all(&self.pool)
            .await?;
        Ok(projects)
    }

    async fn get_projects_by_node_version(&self, version: &str) -> Result<Vec<Project>> {
        let projects = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE node_version = ?")
            .bind(version)
            .fetch_all(&self.pool)
            .await?;
        Ok(projects)
    }

    async fn reset_projects_php_version(&self, version: &str) -> Result<u64> {
        let now = Utc::now().to_rfc3339();
        let result = sqlx::query("UPDATE projects SET php_version = 'default', updated_at = ? WHERE php_version = ?")
            .bind(&now)
            .bind(version)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected())
    }

    async fn reset_projects_node_version(&self, version: &str) -> Result<u64> {
        let now = Utc::now().to_rfc3339();
        let result = sqlx::query("UPDATE projects SET node_version = 'default', updated_at = ? WHERE node_version = ?")
            .bind(&now)
            .bind(version)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected())
    }

    async fn update_sharing_password(&self, id: &str, password: Option<&str>, hash: Option<&str>) -> Result<()> {
        let now = Utc::now().to_rfc3339();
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

    async fn delete(&self, id: &str) -> Result<()> {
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

/// Repository trait for WatchedDirectory persistence.
pub trait WatchedDirectoryRepository: Send + Sync {
    /// Gets all watched directories.
    async fn get_all(&self) -> Result<Vec<WatchedDirectory>>;

    /// Gets a watched directory by path.
    async fn get_by_path(&self, path: &str) -> Result<Option<WatchedDirectory>>;

    /// Creates a new watched directory.
    async fn create(&self, path: &str) -> Result<WatchedDirectory>;

    /// Deletes a watched directory by ID.
    /// Projects are deleted via ON DELETE CASCADE.
    async fn delete(&self, id: &str) -> Result<()>;
}

// ============================================================================
// FREE FUNCTIONS (for callers with only &SqlitePool)
// ============================================================================

/// Gets a project by ID.
pub async fn get_project_by_id(pool: &SqlitePool, id: &str) -> Result<Project> {
    SqliteProjectRepository::new(pool.clone()).get_by_id(id).await
}

/// Gets all projects.
pub async fn get_all_projects(pool: &SqlitePool) -> Result<Vec<Project>> {
    SqliteProjectRepository::new(pool.clone()).get_all().await
}

/// Gets distinct PHP versions used by projects.
pub async fn get_distinct_php_versions(pool: &SqlitePool) -> Result<Vec<String>> {
    SqliteProjectRepository::new(pool.clone()).get_distinct_php_versions().await
}

/// Gets all projects using a specific PHP version.
pub async fn get_projects_by_php_version(pool: &SqlitePool, version: &str) -> Result<Vec<Project>> {
    SqliteProjectRepository::new(pool.clone()).get_projects_by_php_version(version).await
}

/// Gets all projects using a specific Node.js version.
pub async fn get_projects_by_node_version(pool: &SqlitePool, version: &str) -> Result<Vec<Project>> {
    SqliteProjectRepository::new(pool.clone()).get_projects_by_node_version(version).await
}

/// Resets all projects using a specific PHP version to "default".
pub async fn reset_projects_php_version(pool: &SqlitePool, version: &str) -> Result<u64> {
    SqliteProjectRepository::new(pool.clone()).reset_projects_php_version(version).await
}

/// Resets all projects using a specific Node.js version to "default".
pub async fn reset_projects_node_version(pool: &SqlitePool, version: &str) -> Result<u64> {
    SqliteProjectRepository::new(pool.clone()).reset_projects_node_version(version).await
}

/// Updates the sharing password for a project.
pub async fn update_sharing_password(
    pool: &SqlitePool,
    project_id: &str,
    password: Option<&str>,
    hash: Option<&str>,
) -> Result<()> {
    SqliteProjectRepository::new(pool.clone()).update_sharing_password(project_id, password, hash).await
}

// ============================================================================
// WATCHED DIRECTORY REPOSITORY IMPL
// ============================================================================

/// SQLite implementation of WatchedDirectoryRepository.
#[derive(Clone)]
pub struct SqliteWatchedDirectoryRepository {
    pool: SqlitePool,
}

impl SqliteWatchedDirectoryRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

impl WatchedDirectoryRepository for SqliteWatchedDirectoryRepository {
    async fn get_all(&self) -> Result<Vec<WatchedDirectory>> {
        let dirs = sqlx::query_as::<_, WatchedDirectory>(
            "SELECT * FROM watched_directories ORDER BY path",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(dirs)
    }

    async fn get_by_path(&self, path: &str) -> Result<Option<WatchedDirectory>> {
        let dir = sqlx::query_as::<_, WatchedDirectory>(
            "SELECT * FROM watched_directories WHERE path = ?",
        )
        .bind(path)
        .fetch_optional(&self.pool)
        .await?;
        Ok(dir)
    }

    async fn create(&self, path: &str) -> Result<WatchedDirectory> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();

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

    async fn delete(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM watched_directories WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
