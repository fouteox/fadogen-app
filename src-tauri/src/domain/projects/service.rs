//! Project business logic service.

use super::model::{CreateProjectRequest, Project, WatchedDirectory};
use super::repository::{
    get_default_php_version, ProjectRepository, SqliteProjectRepository,
    SqliteWatchedDirectoryRepository, WatchedDirectoryRepository,
};
use crate::domain::services::caddy;
use crate::error::{AppError, Result};
use log::warn;
use sqlx::SqlitePool;
use std::path::Path;
use std::sync::Arc;

/// Service for project business logic.
///
/// Handles hostname generation, project creation with validation,
/// and coordinating between repositories and external services (Caddy).
pub struct ProjectService {
    project_repo: Arc<dyn ProjectRepository>,
    watched_dir_repo: Arc<dyn WatchedDirectoryRepository>,
    pool: SqlitePool,
}

impl ProjectService {
    /// Creates a new ProjectService with SQLite repositories.
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            project_repo: Arc::new(SqliteProjectRepository::new(pool.clone())),
            watched_dir_repo: Arc::new(SqliteWatchedDirectoryRepository::new(pool.clone())),
            pool,
        }
    }

    /// Gets all projects.
    pub async fn list_projects(&self) -> Result<Vec<Project>> {
        self.project_repo.get_all().await
    }

    /// Gets a project by ID.
    pub async fn get_project(&self, id: &str) -> Result<Project> {
        self.project_repo.get_by_id(id).await
    }

    /// Gets a project by path if it exists.
    pub async fn get_project_by_path(&self, path: &str) -> Result<Option<Project>> {
        self.project_repo.get_by_path(path).await
    }

    /// Gets projects belonging to a watched directory.
    #[allow(dead_code)]
    pub async fn get_projects_by_watched_directory(
        &self,
        watched_dir_id: &str,
    ) -> Result<Vec<Project>> {
        self.project_repo.get_by_watched_directory(watched_dir_id).await
    }

    /// Creates a new project with a unique hostname.
    pub async fn create_project(&self, request: CreateProjectRequest) -> Result<Project> {
        // Check if project already exists at this path
        if self.project_repo.get_by_path(&request.path).await?.is_some() {
            return Err(AppError::ProjectAlreadyExists(request.path));
        }

        // Generate unique hostname
        let hostname = self.generate_unique_hostname(&request.name).await?;
        let local_url = format!("http://{}.localhost", hostname);

        // Get default PHP version
        let php_version = get_default_php_version(&self.pool).await?;

        // Create the project
        self.project_repo
            .create(request, &local_url, &php_version)
            .await
    }

    /// Updates a project's PHP version.
    pub async fn update_project_php_version(
        &self,
        id: &str,
        php_version: &str,
    ) -> Result<Project> {
        self.project_repo.update_php_version(id, php_version).await?;
        self.project_repo.get_by_id(id).await
    }

    /// Deletes a project.
    pub async fn delete_project(&self, id: &str) -> Result<()> {
        let project = self.project_repo.get_by_id(id).await?;

        // Remove Caddyfile
        if let Err(e) = caddy::remove_project_caddyfile(&project.name) {
            warn!(
                "[Projects] Failed to remove Caddyfile for '{}': {}",
                project.name, e
            );
        }

        // Delete from database
        self.project_repo.delete(id).await
    }

    /// Lists all watched directories.
    pub async fn list_watched_directories(&self) -> Result<Vec<WatchedDirectory>> {
        self.watched_dir_repo.get_all().await
    }

    /// Gets a watched directory by path if it exists.
    #[allow(dead_code)]
    pub async fn get_watched_directory_by_path(
        &self,
        path: &str,
    ) -> Result<Option<WatchedDirectory>> {
        self.watched_dir_repo.get_by_path(path).await
    }

    /// Creates a new watched directory.
    pub async fn create_watched_directory(&self, path: &str) -> Result<WatchedDirectory> {
        // Check if already watching
        if let Some(existing) = self.watched_dir_repo.get_by_path(path).await? {
            return Ok(existing);
        }

        self.watched_dir_repo.create(path).await
    }

    /// Deletes a watched directory and removes associated Caddyfiles.
    pub async fn delete_watched_directory(&self, id: &str) -> Result<()> {
        // Get projects to remove their Caddyfiles
        let projects = self.project_repo.get_by_watched_directory(id).await?;
        for project in projects {
            if let Err(e) = caddy::remove_project_caddyfile(&project.name) {
                warn!(
                    "[Projects] Failed to remove Caddyfile for '{}': {}",
                    project.name, e
                );
            }
        }

        // Delete from database (cascades to projects)
        self.watched_dir_repo.delete(id).await
    }

    /// Scans a directory and creates projects for each valid subdirectory.
    pub async fn scan_directory_for_projects(
        &self,
        watched_dir_id: &str,
        watched_path: &Path,
    ) -> Result<Vec<Project>> {
        let mut projects = Vec::new();

        let entries = std::fs::read_dir(watched_path)?;

        for entry in entries {
            let entry = entry?;
            let metadata = entry.metadata()?;

            // Skip files and hidden directories
            if !metadata.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }

            let path_str = entry.path().display().to_string();

            // Skip if project already exists at this path
            if self.project_repo.get_by_path(&path_str).await?.is_some() {
                continue;
            }

            // Create the project
            let request = CreateProjectRequest {
                name,
                path: path_str,
                watched_directory_id: Some(watched_dir_id.to_string()),
            };

            match self.create_project(request).await {
                Ok(project) => projects.push(project),
                Err(e) => {
                    log::warn!("Failed to create project: {}", e);
                }
            }
        }

        Ok(projects)
    }

    /// Generates a unique hostname, appending -2, -3, etc. on collision.
    async fn generate_unique_hostname(&self, base_name: &str) -> Result<String> {
        let sanitized = caddy::sanitize_hostname(base_name);

        let mut hostname = sanitized.clone();
        let mut suffix = 2;

        loop {
            let local_url = format!("http://{}.localhost", hostname);

            if !self.project_repo.local_url_exists(&local_url).await? {
                return Ok(hostname);
            }

            hostname = format!("{}-{}", sanitized, suffix);
            suffix += 1;

            if suffix > 100 {
                return Err(AppError::HostnameCollision(base_name.to_string()));
            }
        }
    }
}
