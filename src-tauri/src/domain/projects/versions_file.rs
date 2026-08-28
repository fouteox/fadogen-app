//! .tool-versions file management for project version configuration.

use super::model::VERSION_DEFAULT;
use super::repository::SqliteProjectRepository;
use crate::domain::projects::Project;
type Result<T> = super::error::Result<T>;
use sqlx::SqlitePool;
use std::path::Path;

const TOOL_VERSIONS_FILE: &str = ".tool-versions";

/// Writes the .tool-versions file to the project directory.
/// Format: `<tool> <version>` per line (asdf-compatible).
/// Only writes non-"default" versions.
pub fn write_tool_versions_file(project_path: &Path, php_version: &str) -> Result<()> {
    let file_path = project_path.join(TOOL_VERSIONS_FILE);

    let mut lines = Vec::new();

    if php_version != VERSION_DEFAULT {
        lines.push(format!("php {}", php_version));
    }

    if lines.is_empty() {
        if file_path.exists() {
            std::fs::remove_file(&file_path)?;
            log::debug!(
                "[Projects] Removed .tool-versions from {}",
                file_path.display()
            );
        }
    } else {
        let content = lines.join("\n") + "\n";
        std::fs::write(&file_path, content)?;
        log::debug!("[Projects] Wrote .tool-versions to {}", file_path.display());
    }

    Ok(())
}

/// Re-fetches affected projects and updates their `.tool-versions` files.
///
/// Used after resetting project versions (e.g., when a PHP version is removed).
/// Returns the updated projects for event emission, plus the per-project
/// file-write failures — swallowed, a stale file would keep steering the
/// shell integration to a removed version while the already-default row
/// makes every later repair skip it (review of PR #63).
pub async fn sync_tool_versions_for_projects(
    pool: &SqlitePool,
    project_ids: Vec<String>,
    context: &str,
) -> (Vec<Project>, Vec<(String, String)>) {
    let repo = SqliteProjectRepository::new(pool.clone());
    let mut updated = Vec::new();
    let mut failures = Vec::new();

    for project_id in project_ids {
        if let Ok(project) = repo.get_by_id(&project_id).await {
            let project_path = Path::new(&project.path);
            if project_path.exists()
                && let Err(e) = write_tool_versions_file(project_path, &project.php_version)
            {
                log::error!(
                    "[{}] Failed to update .tool-versions for '{}': {}",
                    context,
                    project.name,
                    e
                );
                failures.push((project.id.clone(), e.to_string()));
            }
            updated.push(project);
        }
    }

    (updated, failures)
}
