use super::*;
use crate::domain::projects::discovery::{confirmed_missing, discovered};
use crate::domain::projects::model::WatchedDirectory;
use std::path::Path;

impl ProjectService {
    /// Lists the projects registered under one watched directory.
    pub async fn projects_of_watched_directory(
        &self,
        watched_dir_id: &str,
    ) -> Result<Vec<Project>> {
        self.project_repo
            .get_by_watched_directory(watched_dir_id)
            .await
    }

    /// Lists all watched directories.
    pub async fn list_watched_directories(&self) -> Result<Vec<WatchedDirectory>> {
        self.watched_dir_repo.get_all().await
    }

    /// Creates a new watched directory.
    pub async fn create_watched_directory(&self, path: &str) -> Result<WatchedDirectory> {
        if let Some(existing) = self.watched_dir_repo.get_by_path(path).await? {
            return Ok(existing);
        }

        self.watched_dir_repo.create(path).await
    }

    /// Deletes a watched directory and removes associated Caddyfiles.
    /// Returns the deleted projects so the caller can emit events and tear down
    /// per-project resources (e.g. tunnels) from a single authoritative set.
    pub async fn delete_watched_directory(&self, id: &str) -> Result<Vec<Project>> {
        let projects = self.project_repo.get_by_watched_directory(id).await?;

        // Every tombstone is staged BEFORE any teardown: one failed write
        // refuses the whole deletion while every project is still fully
        // operational. The Caddyfiles only go AFTER the rows commit, like
        // the single deletion (review of PR #63).
        for project in &projects {
            write_deletion_tombstone(project)?;
        }

        self.watched_dir_repo.delete(id).await?;
        // Removed AGAIN after the rows committed, like the single deletion:
        // an overlapping container gesture can have recreated a Caddyfile
        // while a row still existed (review of PR #63).
        for project in &projects {
            if let Err(e) = caddy::remove_project_caddyfile(project) {
                warn!(
                    "[Projects] Failed to remove Caddyfile for '{}': {}",
                    project.name, e
                );
            }
        }
        // Like the single deletion: terminals in these trees run their PHP
        // on the host again before the orphan sweep removes their pods.
        self.rewrite_project_index().await;
        Ok(projects)
    }

    /// Scans a directory and creates projects for each valid subdirectory.
    pub async fn scan_directory_for_projects(
        &self,
        watched_dir_id: &str,
        watched_path: &Path,
    ) -> Result<Vec<Project>> {
        let mut projects = Vec::new();

        let path_owned = watched_path.to_path_buf();

        let id = watched_dir_id.to_string();
        let candidates = tokio::task::spawn_blocking(move || {
            let mut candidates = Vec::new();
            for entry in std::fs::read_dir(path_owned)? {
                let entry = entry?;
                if entry.file_type()?.is_dir()
                    && let Some(request) = discovered(&entry.path(), &id)
                {
                    candidates.push(request);
                }
            }
            Ok::<_, std::io::Error>(candidates)
        })
        .await
        .map_err(std::io::Error::other)??;
        for request in candidates {
            if self
                .project_repo
                .get_by_path(&request.path)
                .await?
                .is_some()
            {
                continue;
            }
            match self.create_project(request).await {
                Ok(project) => projects.push(project),
                Err(e) => {
                    log::warn!("Failed to create project: {}", e);
                }
            }
        }

        Ok(projects)
    }

    /// Checks if a project name is available in the given watched directory.
    ///
    /// Returns `true` if the name can be used (no conflict in DB or filesystem).
    pub async fn check_project_name_available(
        &self,
        watched_directory_id: &str,
        project_name: &str,
    ) -> Result<bool> {
        let dir = self
            .watched_dir_repo
            .get_by_id(watched_directory_id)
            .await?
            .ok_or_else(|| {
                ProjectError::NotFound(format!(
                    "Watched directory not found: {}",
                    watched_directory_id
                ))
            })?;

        let full_path = std::path::PathBuf::from(&dir.path).join(project_name);
        let path_str = full_path.display().to_string();

        if self.project_repo.get_by_path(&path_str).await?.is_some() {
            return Ok(false);
        }

        let available = tokio::task::spawn_blocking(move || confirmed_missing(&full_path))
            .await
            .map_err(std::io::Error::other)?;

        Ok(available)
    }

    /// Removes projects whose path no longer exists on the filesystem, and
    /// returns them.
    pub async fn cleanup_missing_projects(&self) -> Result<Vec<Project>> {
        let projects = self.project_repo.get_all().await?;
        let mut removed = Vec::new();

        for project in projects
            .into_iter()
            .filter(|p| confirmed_missing(Path::new(&p.path)))
        {
            log::info!(
                "[Projects] Removing missing project '{}': {}",
                project.name,
                project.path
            );
            match self.delete_project(&project.id).await {
                Ok(()) => removed.push(project),
                Err(e) => warn!(
                    "[Projects] Failed to delete project '{}': {}",
                    project.name, e
                ),
            }
        }

        Ok(removed)
    }

    /// Scans all watched directories for new projects.
    pub async fn scan_all_watched_directories(&self) -> Result<Vec<Project>> {
        let dirs = self.watched_dir_repo.get_all().await?;
        let mut all_projects = Vec::new();

        for dir in dirs {
            let path = Path::new(&dir.path);
            if !path.exists() {
                continue;
            }

            match self.scan_directory_for_projects(&dir.id, path).await {
                Ok(projects) => all_projects.extend(projects),
                Err(e) => log::warn!("[Projects] Failed to scan '{}': {}", dir.path, e),
            }
        }

        Ok(all_projects)
    }

    /// Removes watched directories whose path no longer exists on the
    /// filesystem, and returns the count of directories and the projects
    /// removed with them.
    pub async fn cleanup_missing_watched_directories(&self) -> Result<(usize, Vec<Project>)> {
        let dirs = self.watched_dir_repo.get_all().await?;
        let mut removed = 0;
        let mut projects = Vec::new();

        for dir in dirs
            .into_iter()
            .filter(|d| confirmed_missing(Path::new(&d.path)))
        {
            log::info!(
                "[Projects] Removing missing watched directory: {}",
                dir.path
            );
            match self.delete_watched_directory(&dir.id).await {
                Ok(deleted) => {
                    removed += 1;
                    projects.extend(deleted);
                }
                Err(e) => warn!(
                    "[Projects] Failed to delete watched directory '{}': {}",
                    dir.path, e
                ),
            }
        }

        Ok((removed, projects))
    }
}
