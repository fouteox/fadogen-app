//! .tool-versions file management for project version configuration.

use crate::domain::projects::Project;
use crate::error::Result;
use super::repository as project_repo;
use sqlx::SqlitePool;
use std::path::Path;

const TOOL_VERSIONS_FILE: &str = ".tool-versions";

/// Writes the .tool-versions file to the project directory.
/// Format: `<tool> <version>` per line (asdf-compatible).
/// Only writes non-"default" versions.
pub fn write_tool_versions_file(
    project_path: &Path,
    php_version: &str,
    node_version: &str,
) -> Result<()> {
    let file_path = project_path.join(TOOL_VERSIONS_FILE);

    let mut lines = Vec::new();

    if php_version != "default" {
        lines.push(format!("php {}", php_version));
    }

    if node_version != "default" {
        lines.push(format!("nodejs {}", node_version));
    }

    if lines.is_empty() {
        // No specific versions, remove file if exists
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
        log::debug!(
            "[Projects] Wrote .tool-versions to {}",
            file_path.display()
        );
    }

    Ok(())
}

/// Re-fetches affected projects and updates their `.tool-versions` files.
///
/// Used after resetting project versions (e.g., when a PHP or Node version is removed).
/// Returns the updated projects for event emission.
pub async fn sync_tool_versions_for_projects(
    pool: &SqlitePool,
    project_ids: Vec<String>,
    context: &str,
) -> Vec<Project> {
    let mut updated = Vec::new();

    for project_id in project_ids {
        if let Ok(project) = project_repo::get_project_by_id(pool, &project_id).await {
            let project_path = Path::new(&project.path);
            if project_path.exists() {
                if let Err(e) = write_tool_versions_file(
                    project_path,
                    &project.php_version,
                    &project.node_version,
                ) {
                    log::error!(
                        "[{}] Failed to update .tool-versions for '{}': {}",
                        context,
                        project.name,
                        e
                    );
                }
            }
            updated.push(project);
        }
    }

    updated
}
