//! Project and watched directory management module.
//!
//! Handles project CRUD, directory watching, and auto-discovery.

use crate::caddy::{self, RunningCaddy};
use crate::db;
use crate::error::{AppError, Result};
use crate::models::{Project, WatchedDirectory};
use crate::AppState;

use chrono::Utc;
use futures::StreamExt;
use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::RwLock;
use uuid::Uuid;

// ============================================================================
// WATCHER HANDLE
// ============================================================================

/// Holds a directory watcher. The watcher stops when this is dropped.
pub struct WatcherHandle {
    _watcher: RecommendedWatcher,
}

// ============================================================================
// DATABASE HELPERS - WATCHED DIRECTORIES
// ============================================================================

async fn insert_watched_directory(pool: &SqlitePool, path: &str) -> Result<WatchedDirectory> {
    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();

    sqlx::query(
        "INSERT INTO watched_directories (id, path, created_at) VALUES (?, ?, ?)",
    )
    .bind(&id)
    .bind(path)
    .bind(&now)
    .execute(pool)
    .await?;

    Ok(WatchedDirectory {
        id,
        path: path.to_string(),
        created_at: now,
    })
}

pub async fn list_watched_directories_internal(
    pool: &SqlitePool,
) -> Result<Vec<WatchedDirectory>> {
    let dirs = sqlx::query_as::<_, WatchedDirectory>("SELECT * FROM watched_directories")
        .fetch_all(pool)
        .await?;
    Ok(dirs)
}

async fn delete_watched_directory_internal(pool: &SqlitePool, id: &str) -> Result<()> {
    // Projects are deleted via ON DELETE CASCADE
    sqlx::query("DELETE FROM watched_directories WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

// ============================================================================
// DATABASE HELPERS - PROJECTS
// ============================================================================

async fn get_project_by_path(pool: &SqlitePool, path: &str) -> Result<Option<Project>> {
    let project = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE path = ?")
        .bind(path)
        .fetch_optional(pool)
        .await?;
    Ok(project)
}

async fn delete_project_internal(pool: &SqlitePool, id: &str) -> Result<()> {
    sqlx::query("DELETE FROM projects WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

// ============================================================================
// HOSTNAME GENERATION
// ============================================================================

/// Generates a unique hostname, appending -2, -3, etc. on collision.
async fn generate_unique_hostname(pool: &SqlitePool, base_name: &str) -> Result<String> {
    let sanitized = caddy::sanitize_hostname(base_name);

    let mut hostname = sanitized.clone();
    let mut suffix = 2;

    loop {
        let local_url = format!("http://{}.localhost", hostname);
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE local_url = ?)",
        )
        .bind(&local_url)
        .fetch_one(pool)
        .await?;

        if !exists {
            return Ok(hostname);
        }

        hostname = format!("{}-{}", sanitized, suffix);
        suffix += 1;

        if suffix > 100 {
            return Err(AppError::HostnameCollision(base_name.to_string()));
        }
    }
}

// ============================================================================
// PROJECT CREATION
// ============================================================================

/// Creates a new project in the database.
async fn create_project(
    pool: &SqlitePool,
    name: &str,
    path: &str,
    watched_directory_id: Option<&str>,
) -> Result<Project> {
    let id = Uuid::new_v4().to_string();
    let hostname = generate_unique_hostname(pool, name).await?;
    let local_url = format!("http://{}.localhost", hostname);
    let now = Utc::now().to_rfc3339();

    // Get default PHP version
    let php_version = db::get_default_php_version(pool).await?;

    sqlx::query(
        r#"INSERT INTO projects
           (id, path, name, local_url, php_version, watched_directory_id, created_at, updated_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?)"#,
    )
    .bind(&id)
    .bind(path)
    .bind(name)
    .bind(&local_url)
    .bind(&php_version)
    .bind(watched_directory_id)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    Ok(Project {
        id,
        path: path.to_string(),
        name: name.to_string(),
        local_url,
        php_version,
        watched_directory_id: watched_directory_id.map(String::from),
        created_at: now.clone(),
        updated_at: now,
    })
}

// ============================================================================
// DIRECTORY SCANNING
// ============================================================================

/// Scans a directory and creates projects for each subdirectory.
async fn scan_and_create_projects(
    app: &AppHandle,
    pool: &SqlitePool,
    watched_dir_id: &str,
    watched_path: &Path,
    running_caddy: Arc<RwLock<Option<RunningCaddy>>>,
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
        if let Some(_existing) = get_project_by_path(pool, &path_str).await? {
            continue;
        }

        // Create the project
        let project = create_project(pool, &name, &path_str, Some(watched_dir_id)).await?;

        // Generate Caddyfile
        let _ = caddy::reconcile_and_reload_project(
            app,
            pool,
            &project.id,
            running_caddy.clone(),
        )
        .await;

        projects.push(project);
    }

    Ok(projects)
}

// ============================================================================
// DIRECTORY WATCHING
// ============================================================================

/// Starts watching a directory for new subdirectories.
pub fn start_directory_watcher(
    app_handle: AppHandle,
    path: PathBuf,
    watched_dir_id: String,
) -> Result<WatcherHandle> {
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<notify::Result<Event>>();

    let mut watcher = RecommendedWatcher::new(
        move |result| {
            let _ = tx.unbounded_send(result);
        },
        Config::default(),
    )
    .map_err(|e| AppError::WatcherError(e.to_string()))?;

    // Watch non-recursively (only first level subdirectories)
    watcher
        .watch(&path, RecursiveMode::NonRecursive)
        .map_err(|e| AppError::WatcherError(e.to_string()))?;

    // Spawn async task to handle events
    let app = app_handle.clone();
    let dir_id = watched_dir_id.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(result) = rx.next().await {
            if let Ok(event) = result {
                handle_fs_event(&app, &dir_id, event).await;
            }
        }
    });

    Ok(WatcherHandle { _watcher: watcher })
}

/// Handles filesystem events from the watcher.
async fn handle_fs_event(app: &AppHandle, watched_dir_id: &str, event: Event) {
    let state = app.state::<AppState>();

    match event.kind {
        notify::EventKind::Create(_) => {
            for path in event.paths {
                if path.is_dir() {
                    let name = match path.file_name().and_then(|n| n.to_str()) {
                        Some(n) => n.to_string(),
                        None => continue,
                    };

                    // Skip hidden directories
                    if name.starts_with('.') {
                        continue;
                    }

                    let path_str = path.display().to_string();

                    // Skip if already exists
                    if let Ok(Some(_)) = get_project_by_path(&state.db, &path_str).await {
                        continue;
                    }

                    // Create project
                    if let Ok(project) =
                        create_project(&state.db, &name, &path_str, Some(watched_dir_id)).await
                    {
                        // Reconcile Caddy
                        let _ = caddy::reconcile_and_reload_project(
                            app,
                            &state.db,
                            &project.id,
                            state.running_caddy.clone(),
                        )
                        .await;

                        // Emit event to frontend
                        let _ = app.emit("project-created", &project);
                    }
                }
            }
        }
        notify::EventKind::Remove(_) => {
            for path in event.paths {
                let path_str = path.display().to_string();

                // Find and delete project by path
                if let Ok(Some(project)) = get_project_by_path(&state.db, &path_str).await {
                    // Remove Caddyfile first
                    let _ = caddy::remove_project_caddyfile(&project.name);

                    // Delete from DB
                    let _ = delete_project_internal(&state.db, &project.id).await;

                    // Emit event to frontend
                    let _ = app.emit("project-deleted", &project.id);
                }
            }
        }
        _ => {}
    }
}

// ============================================================================
// STARTUP INITIALIZATION
// ============================================================================

/// Restores watchers for all existing watched directories on startup.
pub async fn restore_watchers_on_startup(
    app: &AppHandle,
    pool: &SqlitePool,
    watchers: Arc<RwLock<HashMap<String, WatcherHandle>>>,
) {
    if let Ok(dirs) = list_watched_directories_internal(pool).await {
        for dir in dirs {
            if Path::new(&dir.path).exists() {
                if let Ok(handle) =
                    start_directory_watcher(app.clone(), PathBuf::from(&dir.path), dir.id.clone())
                {
                    let mut watchers_map = watchers.write().await;
                    watchers_map.insert(dir.id, handle);
                }
            }
        }
    }
}

// ============================================================================
// TAURI COMMANDS
// ============================================================================

/// Opens a directory picker and watches the selected directory.
#[tauri::command]
pub async fn pick_and_watch_directory(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<WatchedDirectory> {
    // Open directory picker
    let file_path = app
        .dialog()
        .file()
        .blocking_pick_folder()
        .ok_or_else(|| AppError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "No folder selected",
        )))?;

    // Convert FilePath to PathBuf
    let folder_path = file_path.as_path().ok_or_else(|| {
        AppError::Io(std::io::Error::other("Cannot convert file path"))
    })?;
    let folder_path = folder_path.to_path_buf();
    let path_str = folder_path.display().to_string();

    // Check if already watching this directory
    let existing = sqlx::query_as::<_, WatchedDirectory>(
        "SELECT * FROM watched_directories WHERE path = ?",
    )
    .bind(&path_str)
    .fetch_optional(&state.db)
    .await?;

    if let Some(dir) = existing {
        return Ok(dir);
    }

    // Insert into DB
    let watched_dir = insert_watched_directory(&state.db, &path_str).await?;

    // Scan and create projects for existing subdirectories
    let _ = scan_and_create_projects(
        &app,
        &state.db,
        &watched_dir.id,
        &folder_path,
        state.running_caddy.clone(),
    )
    .await?;

    // Start watching
    let handle = start_directory_watcher(
        app.clone(),
        folder_path,
        watched_dir.id.clone(),
    )?;

    // Store watcher handle
    {
        let mut watchers = state.directory_watchers.write().await;
        watchers.insert(watched_dir.id.clone(), handle);
    }

    Ok(watched_dir)
}

/// Lists all watched directories.
#[tauri::command]
pub async fn list_watched_directories(
    state: State<'_, AppState>,
) -> Result<Vec<WatchedDirectory>> {
    list_watched_directories_internal(&state.db).await
}

/// Removes a watched directory and its projects.
#[tauri::command]
pub async fn remove_watched_directory(
    id: String,
    state: State<'_, AppState>,
) -> Result<()> {
    // Get projects to remove their Caddyfiles
    let projects: Vec<Project> = sqlx::query_as(
        "SELECT * FROM projects WHERE watched_directory_id = ?",
    )
    .bind(&id)
    .fetch_all(&state.db)
    .await?;

    for project in projects {
        let _ = caddy::remove_project_caddyfile(&project.name);
    }

    // Stop watcher
    {
        let mut watchers = state.directory_watchers.write().await;
        watchers.remove(&id);
    }

    // Delete from DB (cascades to projects)
    delete_watched_directory_internal(&state.db, &id).await?;

    Ok(())
}

/// Lists all projects.
#[tauri::command]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>> {
    db::get_all_projects(&state.db).await
}

/// Gets a single project by ID.
#[tauri::command]
pub async fn get_project(id: String, state: State<'_, AppState>) -> Result<Project> {
    db::get_project_by_id(&state.db, &id).await
}

/// Updates a project's PHP version.
#[tauri::command]
pub async fn update_project(
    app: AppHandle,
    id: String,
    php_version: String,
    state: State<'_, AppState>,
) -> Result<Project> {
    let now = Utc::now().to_rfc3339();

    sqlx::query("UPDATE projects SET php_version = ?, updated_at = ? WHERE id = ?")
        .bind(&php_version)
        .bind(&now)
        .bind(&id)
        .execute(&state.db)
        .await?;

    // Reconcile Caddyfile
    let _ = caddy::reconcile_and_reload_project(
        &app,
        &state.db,
        &id,
        state.running_caddy.clone(),
    )
    .await;

    db::get_project_by_id(&state.db, &id).await
}

/// Deletes a project.
#[tauri::command]
pub async fn delete_project(id: String, state: State<'_, AppState>) -> Result<()> {
    let project = db::get_project_by_id(&state.db, &id).await?;

    // Remove Caddyfile
    let _ = caddy::remove_project_caddyfile(&project.name);

    // Delete from DB
    delete_project_internal(&state.db, &id).await?;

    Ok(())
}
