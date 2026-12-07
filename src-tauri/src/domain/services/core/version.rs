//! Shared utilities for versioned tool management (PHP, Node.js).
//!
//! Contains version merging, update detection, and binary patch version helpers.
//! Orchestration logic (download, remove, list) lives in [`super::versioned_runtime`].

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::domain::projects::Project;
use crate::infra::cache;

/// Merges installed and available versions into a sorted, deduplicated list.
pub fn merge_versions(installed: &[String], available: &[String]) -> Vec<String> {
    let set: BTreeSet<&str> = installed
        .iter()
        .chain(available)
        .map(|s| s.as_str())
        .collect();
    set.into_iter().map(|s| s.to_string()).collect()
}

/// Computes update information for an installed version: a newer patch, or the
/// same patch published as another archive.
///
/// Returns `(installed_patch, latest_patch, update_available)`.
pub fn compute_update_info(
    installed_patch: Option<String>,
    latest_patch: Option<String>,
    archives: Archives,
) -> (Option<String>, Option<String>, bool) {
    let update_available = match (&installed_patch, &latest_patch) {
        (Some(i), Some(l)) => cache::is_update_available(i, l) || (i == l && archives.differ()),
        _ => false,
    };
    (installed_patch, latest_patch, update_available)
}

/// The archive an installed version was extracted from, next to the one its
/// catalogue publishes for the same version. Both are SHA-256 digests.
pub struct Archives {
    pub installed: Option<String>,
    pub published: Option<String>,
}

impl Archives {
    /// A rebuild republishes the same patch as another archive. An install
    /// that recorded no archive is offered the published one, and nothing is
    /// offered while the catalogue is unknown.
    fn differ(&self) -> bool {
        self.published.is_some() && self.installed != self.published
    }
}

/// Runs a binary in a blocking task and extracts its patch version from stdout.
///
/// `binary_path`: path to the binary to execute.
/// `args`: arguments to pass (e.g., `["-v"]` for PHP, `["--version"]` for Node).
/// `parse_output`: extracts the version string from stdout.
pub async fn get_installed_patch_from_binary(
    binary_path: PathBuf,
    args: &[&str],
    parse_output: fn(&str) -> Option<String>,
) -> Option<String> {
    if !binary_path.exists() {
        return None;
    }

    let mut cmd = crate::infra::command::silent_cmd(&binary_path);
    for arg in args {
        cmd.arg(arg);
    }

    let cmd_result = tokio::task::spawn_blocking(move || cmd.output().ok())
        .await
        .ok()??;

    if !cmd_result.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&cmd_result.stdout);
    parse_output(&stdout)
}

/// Result of a version removal operation.
pub struct VersionRemovalResult {
    pub new_default: Option<String>,
    pub updated_projects: Vec<Project>,
    /// `.tool-versions` writes that failed while resetting projects to the
    /// default: the rows are committed, so only these entries remember the
    /// stale files (review of PR #63).
    pub tool_version_file_failures: Vec<(String, String)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archives(installed: Option<&str>, published: Option<&str>) -> Archives {
        Archives {
            installed: installed.map(str::to_owned),
            published: published.map(str::to_owned),
        }
    }

    fn update(installed: &str, latest: &str, archives: Archives) -> bool {
        compute_update_info(Some(installed.into()), Some(latest.into()), archives).2
    }

    #[test]
    fn a_newer_patch_is_an_update_whatever_the_archives() {
        assert!(update("8.4.17", "8.4.19", archives(Some("a"), Some("a"))));
        assert!(!update("8.4.19", "8.4.17", archives(Some("a"), Some("b"))));
    }

    #[test]
    fn the_same_patch_is_an_update_only_when_republished_as_another_archive() {
        assert!(update("8.4.19", "8.4.19", archives(Some("a"), Some("b"))));
        assert!(!update("8.4.19", "8.4.19", archives(Some("a"), Some("a"))));
        assert!(update("8.4.19", "8.4.19", archives(None, Some("b"))));
        assert!(!update("8.4.19", "8.4.19", archives(Some("a"), None)));
    }

    #[test]
    fn nothing_is_offered_without_both_patches() {
        let (_, _, available) =
            compute_update_info(None, Some("8.4.19".into()), archives(None, Some("b")));
        assert!(!available);
    }
}
