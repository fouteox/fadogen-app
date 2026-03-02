//! Shared utilities for versioned tool management (PHP, Node.js).
//!
//! Contains version merging, update detection, and binary patch version helpers.
//! Orchestration logic (download, remove, list) lives in [`super::versioned_runtime`].

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::domain::projects::Project;
use crate::infra::cache;

/// Deduplicates and merges two version lists using BTreeSet ordering.
fn merge_deduplicate(installed: &[String], available: &[String]) -> Vec<String> {
    let set: BTreeSet<&str> = installed
        .iter()
        .chain(available)
        .map(|s| s.as_str())
        .collect();
    set.into_iter().map(|s| s.to_string()).collect()
}

/// Merges installed and available versions into a sorted, deduplicated list.
pub fn merge_versions(installed: &[String], available: &[String]) -> Vec<String> {
    merge_deduplicate(installed, available)
}

/// Merges installed and available versions, sorted by numeric key.
pub fn merge_versions_numeric(installed: &[String], available: &[String]) -> Vec<String> {
    let mut result = merge_deduplicate(installed, available);
    result.sort_by_cached_key(|v| v.parse::<u32>().unwrap_or(0));
    result
}

/// Computes update information for an installed version.
///
/// Returns `(installed_patch, latest_patch, update_available)`.
pub fn compute_update_info(
    installed_patch: Option<String>,
    latest_patch: Option<String>,
) -> (Option<String>, Option<String>, bool) {
    let update_available = match (&installed_patch, &latest_patch) {
        (Some(i), Some(l)) => cache::is_update_available(i, l),
        _ => false,
    };
    (installed_patch, latest_patch, update_available)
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
}
