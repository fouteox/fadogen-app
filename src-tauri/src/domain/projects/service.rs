//! Project business logic service.

use super::error::ProjectError;
use super::model::VERSION_DEFAULT;
use super::model::{CreateProjectRequest, Project, WatchedDirectory};
use super::repository::{SqliteProjectRepository, SqliteWatchedDirectoryRepository};
use crate::domain::services::caddy::{self, RunningCaddy};
use crate::domain::services::php::{self, RunningFpm};
use crate::domain::settings::{model::DevMode, repository::get_dev_mode};
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;
use log::warn;

type Result<T> = super::error::Result<T>;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Service for project business logic.
///
/// Handles hostname generation, project creation with validation,
/// and coordinating between repositories and external services (Caddy).
///
/// Uses concrete repository types rather than trait generics to avoid
/// propagating type parameters through AppState and all command handlers.
/// For unit testing, consider extracting pure logic into free functions
/// or making the struct generic when multiple implementations are needed.
#[derive(Clone)]
pub struct ProjectService {
    project_repo: SqliteProjectRepository,
    watched_dir_repo: SqliteWatchedDirectoryRepository,
}

impl ProjectService {
    /// Creates a new ProjectService with SQLite repositories.
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            project_repo: SqliteProjectRepository::new(pool.clone()),
            watched_dir_repo: SqliteWatchedDirectoryRepository::new(pool),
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

    /// Sets the project's Octane opt-in (ADR 0014).
    pub async fn set_octane(&self, id: &str, octane: bool) -> Result<()> {
        self.project_repo.set_octane(id, octane).await
    }

    /// Persists (or clears) a project's creation debt, serialized on its
    /// row: a relaunch reconstructs the pending mode-race warning from it
    /// (review of PR #63).
    pub async fn set_creation_debt(
        &self,
        id: &str,
        debt: Option<&super::model::ProjectReconciliationError>,
    ) -> Result<()> {
        let serialized = match debt {
            Some(entry) => Some(
                serde_json::to_string(entry)
                    .map_err(|e| ProjectError::InvalidInput(e.to_string()))?,
            ),
            None => None,
        };
        self.project_repo
            .set_creation_debt(id, serialized.as_deref())
            .await
    }

    /// The persisted creation debts, deserialized; an unreadable entry is
    /// logged and skipped rather than blocking the rest.
    pub async fn creation_debts(
        &self,
    ) -> Result<Vec<(String, super::model::ProjectReconciliationError)>> {
        Ok(self
            .project_repo
            .creation_debts()
            .await?
            .into_iter()
            .filter_map(|(id, raw)| match serde_json::from_str(&raw) {
                Ok(entry) => Some((id, entry)),
                Err(e) => {
                    log::warn!("[Projects] Creation debt of {id} unreadable, skipped: {e}");
                    None
                }
            })
            .collect())
    }

    /// Creates a new project with a unique hostname.
    pub async fn create_project(&self, request: CreateProjectRequest) -> Result<Project> {
        if self
            .project_repo
            .get_by_path(&request.path)
            .await?
            .is_some()
        {
            return Err(ProjectError::AlreadyExists(request.path));
        }

        let hostname = self.generate_unique_hostname(&request.name).await?;
        let local_url = format!("https://{}.dev.localhost", hostname);

        self.project_repo
            .create(request, &local_url, VERSION_DEFAULT)
            .await
    }

    /// Updates a project's PHP version.
    pub async fn update_project_php_version(&self, id: &str, php_version: &str) -> Result<Project> {
        self.project_repo
            .update_php_version(id, php_version)
            .await?;
        self.project_repo.get_by_id(id).await
    }

    /// Deletes a project.
    pub async fn delete_project(&self, id: &str) -> Result<()> {
        let project = self.project_repo.get_by_id(id).await?;

        // The tombstone is the deletion's fallible precondition: staged
        // BEFORE any teardown, so a refused deletion leaves the project
        // fully operational — Caddyfile included. The Caddyfile itself
        // only goes AFTER the row commit: a busy database would otherwise
        // leave a visible project without its HTTPS route (review of
        // PR #63).
        write_deletion_tombstone(&project)?;

        self.project_repo.delete(id).await?;
        // Removed AGAIN after the row committed: a container gesture
        // holding the mode switch lock can re-reconcile this project's
        // Caddyfile between the first removal and the commit — the row
        // still existed for it. With the row gone, nothing recreates the
        // file after this pass (review of PR #63).
        if let Err(e) = caddy::remove_project_caddyfile(&project) {
            warn!(
                "[Projects] Failed to remove Caddyfile for '{}': {}",
                project.name, e
            );
        }
        Ok(())
    }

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
        let candidates: Vec<(String, String)> = tokio::task::spawn_blocking(move || {
            let mut result = Vec::new();
            let entries = std::fs::read_dir(&path_owned)?;
            for entry in entries {
                let entry = entry?;
                let metadata = entry.metadata()?;
                if !metadata.is_dir() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                let path_str = entry.path().display().to_string();
                result.push((name, path_str));
            }
            Ok::<_, std::io::Error>(result)
        })
        .await
        .map_err(std::io::Error::other)??;

        for (name, path_str) in candidates {
            if self.project_repo.get_by_path(&path_str).await?.is_some() {
                continue;
            }

            let request = CreateProjectRequest {
                name,
                path: path_str,
                watched_directory_id: Some(watched_dir_id.to_string()),
                container_born_on: false,
                octane: false,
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

        let exists = tokio::task::spawn_blocking(move || full_path.exists())
            .await
            .map_err(std::io::Error::other)?;

        Ok(!exists)
    }

    /// Generates a unique hostname, appending -2, -3, etc. on collision.
    async fn generate_unique_hostname(&self, base_name: &str) -> Result<String> {
        let base = caddy::sanitize_hostname(base_name);

        for suffix in 1..=100 {
            let hostname = if suffix == 1 {
                base.clone()
            } else {
                format!("{}-{}", base, suffix)
            };

            let local_url = format!("https://{}.dev.localhost", hostname);
            if !self.project_repo.local_url_exists(&local_url).await? {
                return Ok(hostname);
            }
        }

        Err(ProjectError::HostnameCollision(base_name.to_string()))
    }

    /// Removes projects whose path no longer exists on the filesystem.
    pub async fn cleanup_missing_projects(&self) -> Result<usize> {
        let projects = self.project_repo.get_all().await?;
        let mut removed = 0;

        for project in projects
            .into_iter()
            .filter(|p| !Path::new(&p.path).exists())
        {
            log::info!(
                "[Projects] Removing missing project '{}': {}",
                project.name,
                project.path
            );
            match self.delete_project(&project.id).await {
                Ok(()) => removed += 1,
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

    /// Removes watched directories whose path no longer exists on the filesystem.
    pub async fn cleanup_missing_watched_directories(&self) -> Result<usize> {
        let dirs = self.watched_dir_repo.get_all().await?;
        let mut removed = 0;

        for dir in dirs.into_iter().filter(|d| !Path::new(&d.path).exists()) {
            log::info!(
                "[Projects] Removing missing watched directory: {}",
                dir.path
            );
            match self.delete_watched_directory(&dir.id).await {
                Ok(_) => removed += 1,
                Err(e) => warn!(
                    "[Projects] Failed to delete watched directory '{}': {}",
                    dir.path, e
                ),
            }
        }

        Ok(removed)
    }
}

/// Reconciles Caddy configuration only in Native mode.
///
/// Checks current dev mode and skips reconciliation in Container mode.
/// Returns Ok(()) if mode is Container or reconciliation succeeded.
pub async fn reconcile_caddy_if_native(
    pool: &SqlitePool,
    project_id: &str,
    running_caddy: Arc<RwLock<Option<RunningCaddy>>>,
) -> Result<()> {
    let mode = get_dev_mode(pool).await.unwrap_or_default();
    if mode == DevMode::Native {
        caddy::reconcile_and_reload_project(pool, project_id, running_caddy)
            .await
            .map_err(|e| ProjectError::WatcherError(e.to_string()))?;
    }
    Ok(())
}

/// Side effects after a project is registered in DB.
/// Ensures FPM is running for non-default PHP versions, reconciles Caddy config
/// (if native mode), and emits PROJECT_CREATED event.
pub async fn on_project_registered(
    pool: &SqlitePool,
    project: &Project,
    running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    caddy_running: Arc<RwLock<Option<RunningCaddy>>>,
    emitter: &EventEmitter,
) {
    let mode = get_dev_mode(pool).await.unwrap_or_default();
    if mode == DevMode::Native
        && project.php_version != VERSION_DEFAULT
        && let Err(e) = php::start_fpm_internal(&project.php_version, running_fpm).await
    {
        warn!(
            "[Projects] Failed to start FPM for version '{}': {}",
            project.php_version, e
        );
    }

    if let Err(e) = reconcile_caddy_if_native(pool, &project.id, caddy_running).await {
        warn!(
            "[Projects] Failed to configure Caddy for '{}': {}",
            project.name, e
        );
    }
    emitter.emit_serialized(
        events::PROJECT_CREATED,
        &typed_events::ProjectCreated {
            project: project.clone(),
        },
    );
}

/// Batch side effects: reconcile all project Caddyfiles, single Caddy reload, emit events.
pub async fn on_projects_registered_batch(
    pool: &SqlitePool,
    projects: &[Project],
    caddy_running: Arc<RwLock<Option<RunningCaddy>>>,
    emitter: &EventEmitter,
) {
    if projects.is_empty() {
        return;
    }

    let mode = get_dev_mode(pool).await.unwrap_or_default();
    if mode == DevMode::Native {
        let mut needs_reload = false;
        for project in projects {
            match caddy::reconcile_project_internal(pool, &project.id).await {
                Ok(changed) => needs_reload |= changed,
                Err(e) => warn!(
                    "[Projects] Caddy reconcile failed for '{}': {}",
                    project.name, e
                ),
            }
        }
        if needs_reload && let Err(e) = caddy::reload_if_running(&caddy_running).await {
            warn!("[Projects] Caddy reload failed: {}", e);
        }
    }

    for project in projects {
        emitter.emit_serialized(
            events::PROJECT_CREATED,
            &typed_events::ProjectCreated {
                project: project.clone(),
            },
        );
    }
}

/// Records the project's deletion tombstone, whatever the active mode,
/// BEFORE the row is deleted: only this durable identity can make a
/// reference-less remote residue discoverable by the next Container sweep
/// — a first deposit can strand remote Quadlets before ANY host copy
/// lands, and the deletion may run in Native mode. A failed write refuses
/// the deletion: the row survives as the retryable identity — deleting it
/// anyway would leave the residue undiscoverable forever (review of
/// PR #63). Only an unusable identity is tolerated: a corrupted row must
/// stay deletable, and it never deposited anything nameable anyway.
fn write_deletion_tombstone(project: &Project) -> Result<()> {
    let (Ok(slug), Some(key)) = (
        crate::domain::services::mode::projects::slug_from_local_url(project),
        crate::domain::services::mode::projects::volume_key(&project.id),
    ) else {
        warn!(
            "[Projects] No deletion tombstone for '{}': unusable identity",
            project.name
        );
        return Ok(());
    };
    let reference_dir = crate::infra::paths::units_reference_dir()
        .map_err(|e| ProjectError::InvalidInput(e.to_string()))?;
    crate::domain::services::mode::projects::write_deletion_tombstone(&reference_dir, &slug, &key)
        .map_err(|e| {
            ProjectError::InvalidInput(format!(
                "the deletion tombstone of '{}' could not be written: {e}",
                project.name
            ))
        })
}
