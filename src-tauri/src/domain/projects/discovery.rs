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

/// Whether the directory of a project was deleted, as opposed to a disk or a
/// network share that is not mounted: the entry is gone from a parent that
/// is there. What it answers deletes the project's row, and with it the
/// settings and the volume key its container data hangs on.
///
/// A live event says a parent was read, so its presence is enough. Nothing
/// else tells an empty directory from the mount point a missing disk leaves
/// behind: [`deleted_while_away`] asks for more.
pub(super) fn deleted_from_its_parent(path: &Path) -> bool {
    confirmed_missing(path) && path.parent().is_some_and(Path::is_dir)
}

/// [`deleted_from_its_parent`] with no event to go by, at launch: the parent
/// must also hold something, an empty one being what an unmounted disk looks
/// like. A row kept for the last project of a directory is removed by hand.
pub(super) fn deleted_while_away(path: &Path) -> bool {
    deleted_from_its_parent(path)
        && path
            .parent()
            .and_then(|parent| std::fs::read_dir(parent).ok())
            .is_some_and(|mut entries| entries.next().is_some())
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

    #[test]
    fn an_absent_or_empty_parent_never_says_the_project_was_deleted() {
        let volumes = tempfile::tempdir().unwrap();
        let mount_point = volumes.path().join("External");
        let project = mount_point.join("shop");
        // Not mounted, on a platform that removes the mount point.
        assert!(!deleted_from_its_parent(&project));
        assert!(!deleted_while_away(&project));
        // Not mounted, on one that leaves it empty.
        std::fs::create_dir(&mount_point).unwrap();
        assert!(!deleted_while_away(&project));
        // Mounted, without the project.
        std::fs::create_dir(mount_point.join("blog")).unwrap();
        assert!(deleted_from_its_parent(&project));
        assert!(deleted_while_away(&project));
        // Mounted, with it.
        std::fs::create_dir(&project).unwrap();
        assert!(!deleted_from_its_parent(&project));
        assert!(!deleted_while_away(&project));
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
