//! Filesystem decisions shared by startup scans and live project events.

use super::model::{CreateProjectRequest, DevMode};
use std::path::Path;

pub(super) fn confirmed_missing(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(_) => false,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(e) => {
            log::warn!("[Projects] Cannot inspect {}: {e}", path.display());
            false
        }
    }
}

/// Only losslessly representable paths can be used as database identities.
pub(super) fn discovered(path: &Path, watched_dir_id: &str) -> Option<CreateProjectRequest> {
    let name = path.file_name()?.to_str()?;
    if name.starts_with('.') || !path.is_dir() {
        return None;
    }
    Some(CreateProjectRequest {
        name: name.into(),
        path: path.to_str()?.into(),
        watched_directory_id: Some(watched_dir_id.into()),
        mode: DevMode::Native,
        container_born_on: false,
        octane: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_entry_qualifies_for_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("project");
        assert!(confirmed_missing(&path));
        std::fs::create_dir(&path).unwrap();
        assert!(!confirmed_missing(&path));
    }

    #[cfg(unix)]
    #[test]
    fn a_metadata_failure_never_authorizes_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x".repeat(8192));
        let failure = path.try_exists().unwrap_err();
        assert_ne!(failure.kind(), std::io::ErrorKind::NotFound);
        assert!(!confirmed_missing(&path));
    }

    #[cfg(unix)]
    #[test]
    fn a_temporarily_unavailable_link_target_does_not_remove_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("project");
        std::os::unix::fs::symlink(dir.path().join("unmounted"), &link).unwrap();
        assert!(!confirmed_missing(&link));
    }

    #[test]
    fn a_visible_directory_is_discovered_as_native() {
        let dir = tempfile::tempdir().unwrap();
        let hidden = dir.path().join(".staging");
        let project = dir.path().join("shop");
        std::fs::create_dir(&hidden).unwrap();
        assert!(discovered(&hidden, "watch").is_none());
        std::fs::rename(hidden, &project).unwrap();
        let request = discovered(&project, "watch").unwrap();
        assert_eq!(request.name, "shop");
        assert_eq!(request.watched_directory_id.as_deref(), Some("watch"));
        assert_eq!(request.mode, DevMode::Native);
        assert!(!request.octane && !request.container_born_on);
    }
}
