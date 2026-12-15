//! Project business logic service.

use super::error::ProjectError;
use super::model::VERSION_DEFAULT;
use super::model::{CreateProjectRequest, Project, WatchedDirectory};
use super::repository::{SqliteProjectRepository, SqliteWatchedDirectoryRepository};
use super::server::ProjectServer;
use crate::domain::projects::DevMode;
use crate::domain::services::caddy::{self, RunningCaddy};
use crate::domain::services::php::{self, RunningFpm};
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;
use log::warn;

type Result<T> = super::error::Result<T>;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};

/// Held by each rewrite of the shim's index across the read of the rows
/// and the write of the file. Every change to the rows asks for a rewrite
/// once it has committed, so the rewrite that writes last read the rows
/// after every change that asked for one, and an older read never replaces
/// a newer index. A static, so every [`ProjectService`] of the process
/// shares it.
static PROJECT_INDEX_REWRITE: Mutex<()> = Mutex::const_new(());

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

    pub async fn detect_server(&self, id: &str) -> Result<Project> {
        self.project_repo.detect_server(id).await
    }

    /// Gets a project by path if it exists.
    pub async fn get_project_by_path(&self, path: &str) -> Result<Option<Project>> {
        self.project_repo.get_by_path(path).await
    }

    /// Sets the project's Octane opt-in (ADR 0014).
    pub async fn set_octane(&self, id: &str, octane: bool) -> Result<()> {
        self.project_repo.set_octane(id, octane).await
    }

    /// Records that the data notice was acknowledged for this project: it
    /// announces the copy the switch performs and the divergence of the two
    /// storages, and opens once per project (ADR 0025).
    pub async fn acknowledge_mode_notice(&self, id: &str) -> Result<()> {
        self.project_repo.acknowledge_mode_notice(id).await
    }

    /// Whether any project runs in Container mode (ADR 0025): what decides
    /// that the launch reconciles the Machine at all.
    pub async fn has_container_projects(&self) -> Result<bool> {
        self.project_repo.has_container_projects().await
    }

    /// Whether any container project resolves its pod image from the default
    /// PHP version: what makes a default change subject to the FrankenPHP
    /// image guard (ADR 0025).
    pub async fn has_container_projects_on_default_php(&self) -> Result<bool> {
        self.project_repo
            .has_container_projects_on_default_php()
            .await
    }

    /// Creates a new project with a unique hostname.
    pub async fn create_project(&self, request: CreateProjectRequest) -> Result<Project> {
        self.register(request, None).await
    }

    /// Laravel and Symfony reserve their hostname before their entry point exists.
    pub async fn reserve_php_project(&self, request: CreateProjectRequest) -> Result<Project> {
        self.register(request, Some(ProjectServer::Php)).await
    }

    async fn register(
        &self,
        request: CreateProjectRequest,
        server: Option<ProjectServer>,
    ) -> Result<Project> {
        if self
            .project_repo
            .get_by_path(&request.path)
            .await?
            .is_some()
        {
            return Err(ProjectError::AlreadyExists(request.path));
        }

        let local_url = self.unique_local_url(&request.name).await?;

        let project = match server {
            Some(kind) => {
                self.project_repo
                    .create_with_server(request, &local_url, VERSION_DEFAULT, kind)
                    .await?
            }
            None => {
                self.project_repo
                    .create(request, &local_url, VERSION_DEFAULT)
                    .await?
            }
        };
        // A Native project in the tree of a Container one keeps its
        // terminal on the host from its first run.
        self.rewrite_project_index().await;
        Ok(project)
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
        // fully operational, Caddyfile included. The Caddyfile itself
        // only goes AFTER the row commit: a busy database would otherwise
        // leave a visible project without its HTTPS route (review of
        // PR #63).
        write_deletion_tombstone(&project)?;

        self.project_repo.delete(id).await?;
        // Removed AGAIN after the row committed: a container gesture
        // holding the mode switch lock can re-reconcile this project's
        // Caddyfile between the first removal and the commit, the row
        // still existed for it. With the row gone, nothing recreates the
        // file after this pass (review of PR #63).
        if let Err(e) = caddy::remove_project_caddyfile(&project) {
            warn!(
                "[Projects] Failed to remove Caddyfile for '{}': {}",
                project.name, e
            );
        }
        // A terminal in the tree runs its PHP on the host again, never in a
        // pod the orphan sweep removes.
        self.rewrite_project_index().await;
        Ok(())
    }

    /// Rewrites the index of the projects and their mode that the `php`
    /// shim reads, from every row, one rewrite at a time. A failure is
    /// logged: terminals keep the index they had until the next launch,
    /// creation, mode gesture or deletion rewrites it.
    pub async fn rewrite_project_index(&self) {
        let _rewrite = PROJECT_INDEX_REWRITE.lock().await;
        let written = match self.project_repo.get_all().await {
            Ok(projects) => {
                crate::domain::shell::project_index::write(&projects).map_err(|e| e.to_string())
            }
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = written {
            warn!("[Projects] The index of the projects was not rewritten: {e}");
        }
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
                // A project the watcher discovers is born native: the
                // Container mode is always a deliberate gesture (ADR 0025).
                mode: crate::domain::projects::DevMode::Native,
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

    /// The first local URL no project uses yet, its hostname sanitized from
    /// the name and suffixed -2, -3, etc. on collision.
    async fn unique_local_url(&self, base_name: &str) -> Result<String> {
        let base = caddy::sanitize_hostname(base_name);

        for n in 1..=100 {
            let local_url = format!(
                "https://{}.dev.localhost",
                caddy::hostname_candidate(&base, n)
            );
            if !self.project_repo.local_url_exists(&local_url).await? {
                return Ok(local_url);
            }
        }

        Err(ProjectError::HostnameCollision(base_name.to_string()))
    }

    /// Removes projects whose path no longer exists on the filesystem, and
    /// returns them.
    pub async fn cleanup_missing_projects(&self) -> Result<Vec<Project>> {
        let projects = self.project_repo.get_all().await?;
        let mut removed = Vec::new();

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

        for dir in dirs.into_iter().filter(|d| !Path::new(&d.path).exists()) {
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

/// Reconciles the project's Caddyfile and reloads the Proxy local. The
/// rendering follows the project's own mode (ADR 0025), so this runs for
/// every project: a native one gets its `php_fastcgi` block, a container
/// one its `reverse_proxy` or no file at all.
pub async fn reconcile_project_caddyfile(
    pool: &SqlitePool,
    project_id: &str,
    running_caddy: Arc<RwLock<Option<RunningCaddy>>>,
) -> Result<()> {
    caddy::reconcile_and_reload_project(pool, project_id, running_caddy)
        .await
        .map_err(|e| ProjectError::WatcherError(e.to_string()))?;
    Ok(())
}

/// Side effects after a project is registered in DB.
/// Ensures FPM is running for a native project on a non-default PHP version,
/// reconciles its Caddyfile, and emits PROJECT_CREATED.
pub async fn on_project_registered(
    pool: &SqlitePool,
    project: &Project,
    running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    caddy_running: Arc<RwLock<Option<RunningCaddy>>>,
    emitter: &EventEmitter,
) {
    // A container project runs PHP in its pod and owes the native FPM
    // nothing (ADR 0025).
    if project.mode == DevMode::Native
        && project.php_version != VERSION_DEFAULT
        && let Err(e) = php::start_fpm_internal(&project.php_version, running_fpm).await
    {
        warn!(
            "[Projects] Failed to start FPM for version '{}': {}",
            project.php_version, e
        );
    }

    if let Err(e) = reconcile_project_caddyfile(pool, &project.id, caddy_running).await {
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

    // Every project gets its file, each in the form its own mode asks for
    // (ADR 0025); one reload covers the batch.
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
///, a first deposit can strand remote Quadlets before ANY host copy
/// lands, and the deletion may run in Native mode. A failed write refuses
/// the deletion: the row survives as the retryable identity, deleting it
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::projects::DevMode;
    use crate::domain::services::mode::projects::slug_from_local_url;

    async fn create(service: &ProjectService, name: &str, path: &str) -> String {
        let project = service
            .create_project(CreateProjectRequest {
                name: name.to_string(),
                path: path.to_string(),
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane: false,
            })
            .await
            .expect("create project");
        slug_from_local_url(&project).expect("a generated local URL")
    }

    #[sqlx::test]
    async fn php_generation_reserves_a_php_project_before_scaffolding(pool: SqlitePool) {
        let service = ProjectService::new(pool);
        let parent = tempfile::tempdir().unwrap();
        let project = service
            .reserve_php_project(CreateProjectRequest {
                name: "shop".into(),
                path: parent.path().join("shop").display().to_string(),
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane: false,
            })
            .await
            .unwrap();
        assert_eq!(project.server, ProjectServer::Php);
        assert_eq!(
            service.get_project(&project.id).await.unwrap().server,
            ProjectServer::Php
        );
    }

    #[sqlx::test]
    async fn two_long_names_sharing_their_first_63_characters_get_two_slugs(pool: SqlitePool) {
        let service = ProjectService::new(pool);
        let name = "x".repeat(80);

        let first = create(&service, &name, "/projects/one").await;
        let second = create(&service, &name, "/projects/two").await;

        assert_eq!(first, "x".repeat(63));
        assert_eq!(second, format!("{}-2", "x".repeat(61)));
    }

    #[sqlx::test]
    async fn a_deduplicated_slug_never_doubles_its_hyphen(pool: SqlitePool) {
        // Shortening the base for its `-2` lands right after a hyphen: the
        // hyphen goes, so the suffix is never glued to a doubled one.
        let service = ProjectService::new(pool);
        let name = format!("{}-bbbbb", "a".repeat(60));

        create(&service, &name, "/projects/one").await;
        let second = create(&service, &name, "/projects/two").await;

        assert_eq!(second, format!("{}-2", "a".repeat(60)));
    }
}
