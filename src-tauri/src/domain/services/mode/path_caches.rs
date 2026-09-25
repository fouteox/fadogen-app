//! The caches a framework compiles with the absolute path of the project,
//! purged when a switch moves the project to a side that names its tree
//! otherwise (ADR 0014).
//!
//! Under the path identity both sides read the same names and nothing is
//! purged. Where the Machine renames the tree, a cache compiled on one side
//! names paths the other side does not have. Only files the framework
//! rebuilds by itself are removed: never `storage/app`, the sessions, the
//! logs nor the application cache. The list and the source line behind each
//! entry are in the amendment of ADR 0014 dated 2026-09-25.

use std::path::{Path, PathBuf};

use crate::domain::services::error::{Result, ServiceError};

/// The frameworks a project tree is built on, read off its `composer.json`.
/// A tree may declare neither, a SPA for one, and then owes no purge.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Frameworks {
    pub laravel: bool,
    pub symfony: bool,
}

/// The frameworks `root` declares. A tree without `composer.json` declares
/// none; one that cannot be read or parsed refuses, a purge skipped on a
/// guess would leave the arriving side a stale cache.
pub fn frameworks(root: &Path) -> Result<Frameworks> {
    let manifest = root.join("composer.json");
    let text = match std::fs::read_to_string(&manifest) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Frameworks::default()),
        Err(e) => return Err(not_purged(&manifest, e)),
    };
    let json: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| not_purged(&manifest, e))?;
    Ok(Frameworks {
        laravel: requires_any(&json, &["laravel/framework"]),
        symfony: declares_symfony(&json),
    })
}

/// Whether a parsed `composer.json` makes the tree a Symfony application:
/// it requires symfony/framework-bundle or symfony/runtime. The one criterion
/// the purge and the `.env` cascade share.
pub(super) fn declares_symfony(json: &serde_json::Value) -> bool {
    requires_any(json, &["symfony/framework-bundle", "symfony/runtime"])
}

fn requires_any(json: &serde_json::Value, packages: &[&str]) -> bool {
    ["require", "require-dev"].iter().any(|section| {
        json.get(*section)
            .and_then(|deps| deps.as_object())
            .is_some_and(|deps| packages.iter().any(|package| deps.contains_key(*package)))
    })
}

/// The Laravel caches written with absolute paths, below the project root:
/// the configuration holds `storage_path()` and its kin, and a route closure
/// has its `__DIR__` and `__FILE__` inlined. Their `APP_CONFIG_CACHE` and
/// `APP_ROUTES_CACHE` overrides are not followed.
const LARAVEL_CACHES: [&str; 2] = [
    "bootstrap/cache/config.php",
    "bootstrap/cache/routes-v7.php",
];

/// Where Symfony's kernel keeps one cache dir per environment, unless
/// `APP_CACHE_DIR` moves it, which is not followed.
const SYMFONY_CACHE_ROOT: &str = "var/cache";

/// The entries of `root` the purge removes, each a file or a whole
/// directory the framework rebuilds.
pub fn plan(root: &Path) -> Result<Vec<PathBuf>> {
    let frameworks = frameworks(root)?;
    let mut entries = Vec::new();
    if frameworks.laravel {
        for cache in LARAVEL_CACHES {
            let path = root.join(cache);
            if present(&path)? {
                entries.push(path);
            }
        }
    }
    if frameworks.symfony {
        for env_dir in directories(&root.join(SYMFONY_CACHE_ROOT))? {
            for entry in children(&env_dir)? {
                match entry.file_name().and_then(|name| name.to_str()) {
                    // The native session handler's files, when a handler
                    // is configured without a save path.
                    Some("sessions") => {}
                    // `cache.app` lives in the pools too: the application's
                    // data, which the framework compiles nothing into.
                    Some("pools") if is_directory(&entry)? => {
                        entries.extend(children(&entry)?.into_iter().filter(|pool| {
                            pool.file_name().and_then(|name| name.to_str()) != Some("app")
                        }))
                    }
                    _ => entries.push(entry),
                }
            }
        }
    }
    Ok(entries)
}

/// Removes every entry [`plan`] names under `root`. The first entry that
/// cannot be removed stops the purge and is named by the failure.
pub fn purge(root: &Path) -> Result<()> {
    for entry in plan(root)? {
        // A symlink is removed as a file: its target lies outside the
        // cache, and `remove_dir_all` would not follow it either.
        let removed = if is_directory(&entry)? {
            std::fs::remove_dir_all(&entry)
        } else {
            std::fs::remove_file(&entry)
        };
        match removed {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(not_purged(&entry, e)),
        }
    }
    Ok(())
}

fn not_purged(path: &Path, detail: impl std::fmt::Display) -> ServiceError {
    ServiceError::PathCachesNotPurged {
        path: path.display().to_string(),
        detail: detail.to_string(),
    }
}

/// Whether `path` exists, a symlink counting as itself.
fn present(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(not_purged(path, e)),
    }
}

/// Whether `path` is a directory itself, never through a symlink.
fn is_directory(path: &Path) -> Result<bool> {
    std::fs::symlink_metadata(path)
        .map(|metadata| metadata.is_dir())
        .map_err(|e| not_purged(path, e))
}

/// The entries of the directory `path`, none when it does not exist.
fn children(path: &Path) -> Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(not_purged(path, e)),
    };
    entries
        .map(|entry| {
            entry
                .map(|entry| entry.path())
                .map_err(|e| not_purged(path, e))
        })
        .collect()
}

/// The directories directly below `path`, a symlink to one excluded: the
/// purge never descends outside the project.
fn directories(path: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in children(path)? {
        if is_directory(&entry)? {
            found.push(entry);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, content: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    const LARAVEL: &str = r#"{"require": {"php": "^8.2", "laravel/framework": "^12.0"}}"#;
    const SYMFONY: &str = r#"{"require": {"php": ">=8.4", "symfony/framework-bundle": "8.1.*"}}"#;

    /// A Laravel tree holding every file its framework writes below
    /// `bootstrap/cache` and `storage`, whatever carries a path or not.
    fn laravel_tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "composer.json", LARAVEL);
        for file in [
            "bootstrap/cache/config.php",
            "bootstrap/cache/routes-v7.php",
            "bootstrap/cache/packages.php",
            "bootstrap/cache/services.php",
            "bootstrap/cache/events.php",
            "storage/framework/views/0123abcd.php",
            "storage/framework/cache/data/ab/cd/abcd",
            "storage/framework/sessions/k2Fq0",
            "storage/framework/maintenance.php",
            "storage/app/private/invoice.pdf",
            "storage/logs/laravel.log",
        ] {
            write(root, file, "<?php return [];");
        }
        dir
    }

    /// A Symfony tree with two environments, sessions and the application
    /// cache stored in the cache dir as FrameworkBundle allows, and logs.
    fn symfony_tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "composer.json", SYMFONY);
        for file in [
            "var/cache/dev/App_KernelDevDebugContainer.php",
            "var/cache/dev/App_KernelDevDebugContainer.php.meta",
            "var/cache/dev/ContainerAbc123/App_KernelDevDebugContainer.php",
            "var/cache/dev/twig/ab/abcdef.php",
            "var/cache/dev/pools/system/x/y",
            "var/cache/dev/pools/app/x/y",
            "var/cache/dev/sessions/sess_k2Fq0",
            "var/cache/prod/App_KernelProdContainer.php",
            "var/cache/prod/url_matching_routes.php",
            "var/log/dev.log",
        ] {
            write(root, file, "<?php return [];");
        }
        dir
    }

    fn sorted(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
        paths.sort();
        paths
    }

    #[test]
    fn laravel_declares_laravel_and_symfony_declares_symfony() {
        let laravel = laravel_tree();
        let symfony = symfony_tree();

        assert_eq!(
            frameworks(laravel.path()).unwrap(),
            Frameworks {
                laravel: true,
                symfony: false
            }
        );
        assert_eq!(
            frameworks(symfony.path()).unwrap(),
            Frameworks {
                laravel: false,
                symfony: true
            }
        );
    }

    #[test]
    fn symfony_runtime_alone_declares_symfony_like_the_env_cascade() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "composer.json",
            r#"{"require-dev": {"symfony/runtime": "8.1.*"}}"#,
        );

        assert!(frameworks(dir.path()).unwrap().symfony);
    }

    #[test]
    fn a_laravel_project_loses_its_config_and_route_caches_alone() {
        let tree = laravel_tree();
        let root = tree.path();

        assert_eq!(
            sorted(plan(root).unwrap()),
            [
                root.join("bootstrap/cache/config.php"),
                root.join("bootstrap/cache/routes-v7.php"),
            ]
        );
    }

    #[test]
    fn a_symfony_project_loses_its_cache_dirs_but_its_sessions_and_app_pool() {
        let tree = symfony_tree();
        let root = tree.path();

        assert_eq!(
            sorted(plan(root).unwrap()),
            [
                root.join("var/cache/dev/App_KernelDevDebugContainer.php"),
                root.join("var/cache/dev/App_KernelDevDebugContainer.php.meta"),
                root.join("var/cache/dev/ContainerAbc123"),
                root.join("var/cache/dev/pools/system"),
                root.join("var/cache/dev/twig"),
                root.join("var/cache/prod/App_KernelProdContainer.php"),
                root.join("var/cache/prod/url_matching_routes.php"),
            ]
        );
    }

    #[test]
    fn a_tree_without_composer_json_owes_nothing() {
        // A SPA: the same file names mean nothing without the framework.
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "bootstrap/cache/config.php", "");
        write(dir.path(), "var/cache/dev/x.php", "");

        assert_eq!(frameworks(dir.path()).unwrap(), Frameworks::default());
        assert!(plan(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn a_composer_json_that_does_not_parse_refuses_the_purge() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "composer.json", "{ not json");

        let failure = plan(dir.path()).expect_err("a guess would skip the purge");
        let ServiceError::PathCachesNotPurged { path, .. } = failure else {
            panic!("unexpected {failure:?}");
        };
        assert_eq!(path, dir.path().join("composer.json").display().to_string());
    }

    #[test]
    fn the_purge_removes_the_plan_and_keeps_everything_else() {
        let laravel = laravel_tree();
        let symfony = symfony_tree();

        purge(laravel.path()).unwrap();
        purge(symfony.path()).unwrap();

        for tree in [laravel.path(), symfony.path()] {
            assert!(plan(tree).unwrap().is_empty(), "{}", tree.display());
        }
        for kept in [
            "bootstrap/cache/packages.php",
            "bootstrap/cache/services.php",
            "bootstrap/cache/events.php",
            "storage/framework/views/0123abcd.php",
            "storage/framework/cache/data/ab/cd/abcd",
            "storage/framework/sessions/k2Fq0",
            "storage/framework/maintenance.php",
            "storage/app/private/invoice.pdf",
            "storage/logs/laravel.log",
        ] {
            assert!(laravel.path().join(kept).exists(), "{kept}");
        }
        for kept in [
            "var/cache/dev/pools/app/x/y",
            "var/cache/dev/sessions/sess_k2Fq0",
            "var/log/dev.log",
        ] {
            assert!(symfony.path().join(kept).exists(), "{kept}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_in_the_cache_is_removed_and_its_target_kept() {
        let tree = symfony_tree();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "kept/file", "data");
        std::os::unix::fs::symlink(
            outside.path().join("kept"),
            tree.path().join("var/cache/dev/linked"),
        )
        .unwrap();

        purge(tree.path()).unwrap();

        assert!(!tree.path().join("var/cache/dev/linked").exists());
        assert!(outside.path().join("kept/file").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_environment_is_never_walked_into() {
        let tree = symfony_tree();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "App_KernelProdContainer.php", "data");
        std::os::unix::fs::symlink(outside.path(), tree.path().join("var/cache/staging")).unwrap();

        purge(tree.path()).unwrap();

        assert!(outside.path().join("App_KernelProdContainer.php").exists());
    }

    #[test]
    fn a_cache_dir_that_cannot_be_read_refuses_and_names_it() {
        let tree = symfony_tree();
        let cache = tree.path().join("var/cache");
        std::fs::remove_dir_all(&cache).unwrap();
        // A file where the directory should be: read_dir fails for any
        // user, root included.
        std::fs::write(&cache, "").unwrap();

        let failure = purge(tree.path()).expect_err("the purge surfaces");
        let ServiceError::PathCachesNotPurged { path, .. } = failure else {
            panic!("unexpected {failure:?}");
        };
        assert_eq!(path, cache.display().to_string());
    }

    #[cfg(unix)]
    #[test]
    fn an_entry_that_cannot_be_removed_stops_the_purge_and_names_it() {
        use std::os::unix::fs::PermissionsExt;
        let tree = laravel_tree();
        let cache = tree.path().join("bootstrap/cache");
        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o555)).unwrap();
        // Root removes from a read-only directory: nothing to prove there.
        let probe = cache.join(".probe");
        if std::fs::write(&probe, "").is_ok() {
            std::fs::remove_file(probe).unwrap();
            std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }

        let failure = purge(tree.path());
        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o755)).unwrap();

        let Err(ServiceError::PathCachesNotPurged { path, .. }) = failure else {
            panic!("unexpected {failure:?}");
        };
        assert!(
            path.starts_with(&cache.display().to_string()),
            "{path} names a planned entry"
        );
    }
}
