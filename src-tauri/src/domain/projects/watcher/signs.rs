//! Which filesystem events say something about a followed project.

use notify::{Event, EventKind, event::ModifyKind};
use std::path::{Path, PathBuf};

/// The files of a project the app reads: those that name its server, those
/// its pages show, and those where it trusts the local proxy.
const SIGNS: [&str; 9] = [
    ".env",
    "Cargo.toml",
    "artisan",
    "bootstrap/app.go",
    "composer.json",
    "go.mod",
    "package.json",
    "public/index.php",
    "src/app.rs",
];

/// The folders of a project that hold a sign, its root included.
pub(super) fn folders(project: &Path) -> impl Iterator<Item = PathBuf> {
    ["", "bootstrap", "public", "src"]
        .map(|folder| project.join(folder))
        .into_iter()
}

#[derive(Debug, PartialEq)]
pub(super) enum Change {
    /// An entry of the watched directory appeared, vanished or was renamed.
    Entry(Event),
    /// A file the app reads changed in these projects.
    Files(Vec<PathBuf>),
    /// The system lost events: nothing says which projects changed.
    Lost,
}

/// What an event says, `None` for the bulk of them. Runs on the thread of the
/// system's watcher for every file written under the directory.
pub(super) fn read(directory: &Path, event: Event) -> Option<Change> {
    if event.need_rescan() {
        return Some(Change::Lost);
    }
    let moved = matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
    );
    let mut projects = Vec::new();
    for path in &event.paths {
        let Ok(relative) = path.strip_prefix(directory) else {
            continue;
        };
        let mut inner = relative.components();
        let Some(name) = inner.next() else { continue };
        let inner = inner.as_path();
        if inner.as_os_str().is_empty() {
            if moved {
                return Some(Change::Entry(event));
            }
        } else if SIGNS.iter().any(|sign| {
            let sign = Path::new(sign);
            inner == sign || (moved && sign.parent() == Some(inner))
        }) {
            projects.push(directory.join(name));
        }
    }
    (!projects.is_empty()).then_some(Change::Files(projects))
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, DataChange, Flag};

    fn change(kind: EventKind, path: &str) -> Option<Change> {
        read(
            Path::new("/code"),
            Event::new(kind).add_path(Path::new("/code").join(path)),
        )
    }

    #[test]
    fn a_file_counts_only_where_the_app_reads_it() {
        let written = EventKind::Modify(ModifyKind::Data(DataChange::Any));
        let shop = Some(Change::Files(vec![Path::new("/code").join("shop")]));
        for sign in SIGNS {
            assert_eq!(change(written, &format!("shop/{sign}")), shop, "{sign}");
        }
        for other in [
            "shop",
            "shop/README.md",
            "shop/public",
            "shop/index.php",
            "shop/node_modules/pkg/package.json",
            "",
        ] {
            assert_eq!(change(written, other), None, "{other}");
        }
    }

    #[test]
    fn a_folder_that_holds_a_sign_counts_when_it_moves() {
        let created = EventKind::Create(CreateKind::Folder);
        let shop = Some(Change::Files(vec![Path::new("/code").join("shop")]));
        assert_eq!(change(created, "shop/public"), shop);
        assert_eq!(change(created, "shop/vendor"), None);
        assert!(matches!(change(created, "shop"), Some(Change::Entry(_))));
    }

    #[test]
    fn every_sign_lies_in_a_watched_folder() {
        let project = Path::new("shop");
        for sign in SIGNS {
            let parent = project.join(sign).parent().unwrap().to_path_buf();
            assert!(folders(project).any(|folder| folder == parent), "{sign}");
        }
    }

    #[test]
    fn lost_events_are_told_apart() {
        let event = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        assert_eq!(read(Path::new("/code"), event), Some(Change::Lost));
    }
}
