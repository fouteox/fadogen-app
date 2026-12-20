//! Which filesystem events say something about a followed project.

use super::super::recognition::MARKERS;
use notify::{Event, EventKind, event::ModifyKind};
use std::path::{Path, PathBuf};

// A queue can write to SQLite continuously. Only its presence affects detection.
const SQLITE: &str = "database/database.sqlite";
const DEPENDENCIES: &str = "node_modules";

fn presence_only(path: &Path) -> bool {
    path == Path::new(SQLITE) || path == Path::new(DEPENDENCIES)
}

/// Files the app reads in addition to the markers used for its list.
fn signs() -> impl Iterator<Item = &'static str> {
    MARKERS.iter().copied().chain([
        ".env",
        ".env.local",
        ".env.local.php",
        ".env.dev",
        ".env.dev.local",
        "bootstrap/app.go",
        "src/app.rs",
        "bootstrap/app.php",
        "bootstrap/cache/config.php",
        "routes/console.php",
        "app/Console/Kernel.php",
        "vendor/autoload.php",
        "vendor/symfony/messenger/composer.json",
        "vendor/pda/pheanstalk/composer.json",
        DEPENDENCIES,
        ".pnp.cjs",
        "npm-shrinkwrap.json",
        SQLITE,
        "bin/console",
        "vendor/laravel/horizon/composer.json",
        "config/horizon.php",
        "vendor/laravel/horizon/config/horizon.php",
        "vendor/laravel/reverb/composer.json",
        "vendor/laravel/pail/composer.json",
        "vendor/inertiajs/inertia-laravel/composer.json",
        "bun.lock",
        "bun.lockb",
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "config/packages/messenger.yaml",
        "config/packages/dev/messenger.yaml",
        "bootstrap/ssr/ssr.js",
        "bootstrap/ssr/ssr.mjs",
    ])
}

/// The folders of a project that hold a sign, its root included.
pub(super) fn folders(project: &Path) -> impl Iterator<Item = PathBuf> {
    signs()
        .flat_map(|file| Path::new(file).ancestors().skip(1))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|folder| project.join(folder))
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
        } else if !moved && presence_only(inner) {
            continue;
        } else if signs().any(|sign| {
            let sign = Path::new(sign);
            inner == sign || (moved && sign.starts_with(inner))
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
        for sign in signs() {
            if presence_only(Path::new(sign)) {
                assert_eq!(change(written, &format!("shop/{sign}")), None);
            } else {
                assert_eq!(change(written, &format!("shop/{sign}")), shop, "{sign}");
            }
        }
        for other in [
            "shop",
            "shop/README.md",
            "shop/public",
            "shop/vendor/index.php",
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
        assert_eq!(change(created, "shop/vendor"), shop);
        assert_eq!(change(created, "shop/node_modules"), shop);
        assert_eq!(change(created, "shop/routes"), shop);
        assert_eq!(change(created, "shop/database/database.sqlite"), shop);
        assert_eq!(change(created, "shop/vendor/laravel"), shop);
        assert_eq!(change(created, "shop/vendor/unrelated"), None);
        assert!(matches!(change(created, "shop"), Some(Change::Entry(_))));
    }

    #[test]
    fn every_sign_lies_in_a_watched_folder() {
        let project = Path::new("shop");
        for sign in signs() {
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
