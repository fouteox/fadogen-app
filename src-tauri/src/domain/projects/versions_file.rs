//! .tool-versions file management for project version configuration.

use super::model::VERSION_DEFAULT;
use super::repository::SqliteProjectRepository;
use crate::domain::projects::Project;
type Result<T> = super::error::Result<T>;
use sqlx::SqlitePool;
use std::path::Path;

const TOOL_VERSIONS_FILE: &str = ".tool-versions";
const PHP_TOOL: &str = "php";

/// Whether a `.tool-versions` line pins the `php` tool.
///
/// The tool name is the line's first token, so a commented-out or blank line
/// never matches.
fn is_php_entry(line: &str) -> bool {
    line.split_whitespace().next() == Some(PHP_TOOL)
}

/// Updates the `php` entry of the project's `.tool-versions` file in place.
///
/// The file is an asdf/mise file owned by the project, not by Spin: every other
/// entry, comment and blank line is kept verbatim and in order. Only the `php`
/// entry is rewritten, the first one when the file pins several, the extra
/// ones being dropped so the file states a single PHP version. A trailing
/// comment on that entry does not survive the rewrite. When the file holds no
/// `php` entry, the pinned version is appended.
///
/// `VERSION_DEFAULT` removes the `php` entry instead of writing one, and the
/// file is deleted only when nothing but whitespace is left of it. A file that
/// holds no `php` entry is left untouched, byte for byte, and a missing one is
/// created only when there is a version to pin.
pub fn write_tool_versions_file(project_path: &Path, php_version: &str) -> Result<()> {
    let file_path = project_path.join(TOOL_VERSIONS_FILE);

    let existing = match std::fs::read_to_string(&file_path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if php_version == VERSION_DEFAULT {
                return Ok(());
            }
            String::new()
        }
        Err(e) => return Err(e.into()),
    };

    let mut php_entry =
        (php_version != VERSION_DEFAULT).then(|| format!("{PHP_TOOL} {php_version}"));
    let mut rewritten: Vec<String> = Vec::new();

    for line in existing.lines() {
        if is_php_entry(line) {
            // The first php entry keeps its position; taking the pinned
            // version here drops any later duplicate.
            if let Some(entry) = php_entry.take() {
                rewritten.push(entry);
            }
        } else {
            rewritten.push(line.to_string());
        }
    }

    // No php entry to update: append one after what the project pinned.
    if let Some(entry) = php_entry {
        rewritten.push(entry);
    }

    if rewritten.iter().map(String::as_str).eq(existing.lines()) {
        return Ok(());
    }

    if rewritten.iter().all(|line| line.trim().is_empty()) {
        std::fs::remove_file(&file_path)?;
        log::debug!(
            "[Projects] Removed .tool-versions from {}",
            file_path.display()
        );
        return Ok(());
    }

    let terminator = if existing.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let content = rewritten.join(terminator) + terminator;
    std::fs::write(&file_path, content)?;
    log::debug!("[Projects] Wrote .tool-versions to {}", file_path.display());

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

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the project's `.tool-versions` back, `None` when it is gone.
    fn read(dir: &tempfile::TempDir) -> Option<String> {
        std::fs::read_to_string(dir.path().join(TOOL_VERSIONS_FILE)).ok()
    }

    /// Seeds a `.tool-versions` the project itself would have written.
    fn seed(dir: &tempfile::TempDir, content: &str) {
        std::fs::write(dir.path().join(TOOL_VERSIONS_FILE), content).expect("seed .tool-versions");
    }

    #[test]
    fn foreign_entries_survive_a_php_change_then_a_reset() {
        let dir = tempfile::tempdir().expect("temp dir");
        seed(&dir, "nodejs 20.11.0\n");

        write_tool_versions_file(dir.path(), "8.4").expect("pin php");
        assert_eq!(read(&dir).as_deref(), Some("nodejs 20.11.0\nphp 8.4\n"));

        write_tool_versions_file(dir.path(), VERSION_DEFAULT).expect("reset php");
        assert_eq!(read(&dir).as_deref(), Some("nodejs 20.11.0\n"));
    }

    #[test]
    fn a_missing_file_is_created_only_for_a_pinned_version() {
        let dir = tempfile::tempdir().expect("temp dir");

        write_tool_versions_file(dir.path(), VERSION_DEFAULT).expect("reset php");
        assert_eq!(read(&dir), None);

        write_tool_versions_file(dir.path(), "8.3").expect("pin php");
        assert_eq!(read(&dir).as_deref(), Some("php 8.3\n"));
    }

    #[test]
    fn comments_blank_lines_and_order_are_preserved() {
        let dir = tempfile::tempdir().expect("temp dir");
        seed(
            &dir,
            "# project toolchain\nnodejs 20.11.0\n\nphp 8.2\nbun 1.1.0\n",
        );

        write_tool_versions_file(dir.path(), "8.4").expect("pin php");
        assert_eq!(
            read(&dir).as_deref(),
            Some("# project toolchain\nnodejs 20.11.0\n\nphp 8.4\nbun 1.1.0\n")
        );
    }

    #[test]
    fn duplicate_php_entries_collapse_into_the_first_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        seed(&dir, "php 8.2\nnodejs 20.11.0\nphp 8.3\n");

        write_tool_versions_file(dir.path(), "8.4").expect("pin php");
        assert_eq!(read(&dir).as_deref(), Some("php 8.4\nnodejs 20.11.0\n"));
    }

    #[test]
    fn a_reset_removes_every_php_entry() {
        let dir = tempfile::tempdir().expect("temp dir");
        seed(&dir, "php 8.2\nnodejs 20.11.0\nphp 8.3\n");

        write_tool_versions_file(dir.path(), VERSION_DEFAULT).expect("reset php");
        assert_eq!(read(&dir).as_deref(), Some("nodejs 20.11.0\n"));
    }

    #[test]
    fn the_file_is_deleted_only_when_the_php_entry_was_all_it_held() {
        let dir = tempfile::tempdir().expect("temp dir");

        seed(&dir, "php 8.3\n");
        write_tool_versions_file(dir.path(), VERSION_DEFAULT).expect("reset php");
        assert_eq!(read(&dir), None);

        seed(&dir, "# pinned by hand\nphp 8.3\n");
        write_tool_versions_file(dir.path(), VERSION_DEFAULT).expect("reset php");
        assert_eq!(read(&dir).as_deref(), Some("# pinned by hand\n"));
    }

    #[test]
    fn a_file_without_a_php_entry_is_left_byte_for_byte_by_a_reset() {
        let dir = tempfile::tempdir().expect("temp dir");
        seed(&dir, "nodejs 20.11.0");

        write_tool_versions_file(dir.path(), VERSION_DEFAULT).expect("reset php");
        assert_eq!(read(&dir).as_deref(), Some("nodejs 20.11.0"));
    }

    #[test]
    fn a_commented_out_php_line_is_not_an_entry() {
        let dir = tempfile::tempdir().expect("temp dir");
        seed(&dir, "# php 8.1\nnodejs 20.11.0\n");

        write_tool_versions_file(dir.path(), "8.4").expect("pin php");
        assert_eq!(
            read(&dir).as_deref(),
            Some("# php 8.1\nnodejs 20.11.0\nphp 8.4\n")
        );
    }
}
