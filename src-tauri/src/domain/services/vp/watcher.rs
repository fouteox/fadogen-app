//! Live view of what vp has installed: a filesystem watcher on vp's data
//! directory, where every installed version is a directory plus a `.lock`
//! file under `js_runtime/node/` or `package_manager/<family>/`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use log::{debug, warn};
use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{EventKind, RecursiveMode};
use notify_debouncer_full::{DebounceEventResult, Debouncer, RecommendedCache, new_debouncer};

use crate::domain::services::error::{Result, ServiceError};
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events::VpEnvChanged;

/// vp's data directory: `VP_HOME` when set, otherwise the parent of the bin
/// directory the `vp` entrypoint was located in.
pub fn vp_data_dir(vp_home: Option<OsString>, vp_binary: Option<&Path>) -> Option<PathBuf> {
    vp_home
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(|| vp_binary?.parent()?.parent().map(Path::to_path_buf))
}

/// Whether an event on a path relative to the data directory is an installed
/// version appearing or disappearing: `js_runtime/node/<v>` or
/// `package_manager/<family>/<v>`, directory or `.lock` file, and nothing
/// deeper (an install writes thousands of files inside the version).
///
/// A directory above a version, created, removed or renamed, counts too.
/// inotify reports nothing born inside a directory before its watch is placed,
/// so a version installed as fast as its family appears shows nothing else. A
/// rename carries no folder flag, and vp keeps no file at those levels: its
/// `js_runtime/node/index_cache.json` sits at the level of a version.
///
/// Only a creation, a modification or a removal counts: notify opens every
/// directory of a subtree it starts watching.
pub fn is_env_change(relative: &Path, kind: &EventKind) -> bool {
    if !matches!(
        kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    ) {
        return false;
    }
    let components: Vec<&str> = relative
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    match components.as_slice() {
        ["js_runtime", "node", version] | ["package_manager", _, version] => {
            let version = version.strip_suffix(".lock").unwrap_or(version);
            version.starts_with(|c: char| c.is_ascii_digit())
        }
        ["js_runtime"] | ["js_runtime", "node"] | ["package_manager"] | ["package_manager", _] => {
            matches!(
                kind,
                EventKind::Create(CreateKind::Folder)
                    | EventKind::Remove(RemoveKind::Folder)
                    | EventKind::Modify(ModifyKind::Name(_))
            )
        }
        _ => false,
    }
}

/// A running watcher; dropping it stops watching.
pub struct VpWatcherHandle {
    _debouncer: Debouncer<notify::RecommendedWatcher, RecommendedCache>,
}

/// Watches vp's data directory and emits [`events::VP_ENV_CHANGED`] at least
/// once after an installed version appeared or disappeared, whoever did it:
/// this app, `vp env install` in a terminal, or a shim downloading the
/// version it resolved. An event that [`is_env_change`] does not count, such
/// as a file written inside a version, causes no emission.
///
/// It can announce one change more than once: the debouncer releases each
/// event on its own timestamp, so a burst that straddles one of its passes
/// comes out in two batches, and the watcher emits once for every batch that
/// holds an event [`is_env_change`] counts. The event only asks to read the
/// disk again.
pub fn start_env_watcher(
    emitter: EventEmitter,
    data_dir: &Path,
    debounce: Duration,
) -> Result<VpWatcherHandle> {
    // Events come back with symlinks resolved (`/var` is `/private/var` on
    // macOS): compare against the canonical root or every strip_prefix misses.
    let root = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let filter_root = root.clone();
    let mut debouncer = new_debouncer(debounce, None, move |result: DebounceEventResult| {
        let events = match result {
            Ok(events) => events,
            Err(errors) => {
                warn!("[vp] Watcher errors: {errors:?}");
                return;
            }
        };
        let changed = events.iter().any(|event| {
            event.paths.iter().any(|path| {
                path.strip_prefix(&filter_root)
                    .is_ok_and(|relative| is_env_change(relative, &event.kind))
            })
        });
        if changed {
            debug!("[vp] Installed versions changed on disk");
            emitter.emit_serialized(events::VP_ENV_CHANGED, &VpEnvChanged);
        }
    })
    .map_err(|e| ServiceError::InitFailed(format!("vp watcher: {e}")))?;
    debouncer
        .watch(&root, RecursiveMode::Recursive)
        .map_err(|e| ServiceError::InitFailed(format!("vp watcher on {}: {e}", root.display())))?;

    Ok(VpWatcherHandle {
        _debouncer: debouncer,
    })
}

/// Starts the watcher for the vp installation found on this machine, if any.
pub fn start_env_watcher_for_installed_vp(emitter: EventEmitter) -> Option<VpWatcherHandle> {
    let binary = super::service::vp_executable();
    let data_dir = vp_data_dir(std::env::var_os("VP_HOME"), binary.as_deref())?;
    if !data_dir.is_dir() {
        return None;
    }
    match start_env_watcher(emitter, &data_dir, Duration::from_millis(500)) {
        Ok(handle) => {
            debug!("[vp] Watching {}", data_dir.display());
            Some(handle)
        }
        Err(e) => {
            warn!("[vp] {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, AccessMode, DataChange, RenameMode};
    use std::sync::{Arc, Mutex};

    #[test]
    fn data_dir_prefers_vp_home() {
        let dir = vp_data_dir(
            Some(OsString::from("/custom/vp")),
            Some(Path::new("/Users/me/.local/share/vite-plus/bin/vp")),
        );
        assert_eq!(dir, Some(PathBuf::from("/custom/vp")));
    }

    /// vp's bin directory lives directly under its data directory.
    #[test]
    fn data_dir_derives_from_the_located_binary() {
        let dir = vp_data_dir(
            None,
            Some(Path::new("/Users/me/.local/share/vite-plus/bin/vp")),
        );
        assert_eq!(dir, Some(PathBuf::from("/Users/me/.local/share/vite-plus")));
    }

    #[test]
    fn data_dir_is_unknown_without_vp() {
        assert_eq!(vp_data_dir(None, None), None);
    }

    const FOLDER_CREATED: EventKind = EventKind::Create(CreateKind::Folder);
    const FOLDER_REMOVED: EventKind = EventKind::Remove(RemoveKind::Folder);
    const FILE_CREATED: EventKind = EventKind::Create(CreateKind::File);
    const DATA_WRITTEN: EventKind = EventKind::Modify(ModifyKind::Data(DataChange::Any));
    const MOVED_IN: EventKind = EventKind::Modify(ModifyKind::Name(RenameMode::To));
    const OPENED: EventKind = EventKind::Access(AccessKind::Open(AccessMode::Any));

    #[test]
    fn a_version_directory_or_lock_is_an_env_change() {
        for (path, kind) in [
            ("js_runtime/node/24.21.0", FOLDER_CREATED),
            ("js_runtime/node/24.21.0.lock", FILE_CREATED),
            ("package_manager/pnpm/10.34.5", FOLDER_REMOVED),
            ("package_manager/bun/1.4.2.lock", DATA_WRITTEN),
        ] {
            assert!(is_env_change(Path::new(path), &kind), "{path} {kind:?}");
        }
    }

    #[test]
    fn files_inside_a_version_and_unrelated_paths_are_not_env_changes() {
        for path in [
            "js_runtime/node/24.21.0/bin/node",
            "package_manager/pnpm/10.34.5/bin/pnpm",
            "js_runtime/node/index_cache.json",
            "bin/vp",
            "current/bin/vp",
        ] {
            for kind in [FOLDER_CREATED, FILE_CREATED, DATA_WRITTEN] {
                assert!(!is_env_change(Path::new(path), &kind), "{path} {kind:?}");
            }
        }
    }

    #[test]
    fn an_ancestor_directory_appearing_or_disappearing_is_an_env_change() {
        for path in [
            "js_runtime",
            "js_runtime/node",
            "package_manager",
            "package_manager/pnpm",
        ] {
            for kind in [FOLDER_CREATED, FOLDER_REMOVED, MOVED_IN] {
                assert!(is_env_change(Path::new(path), &kind), "{path} {kind:?}");
            }
        }
    }

    /// notify opens every directory of a subtree it starts watching.
    #[test]
    fn a_path_merely_opened_is_not_an_env_change() {
        for path in ["js_runtime/node/24.21.0", "package_manager/pnpm"] {
            assert!(!is_env_change(Path::new(path), &OPENED), "{path}");
        }
    }

    #[test]
    fn anything_else_happening_to_an_ancestor_is_not_an_env_change() {
        for path in ["js_runtime/node", "package_manager/pnpm"] {
            for kind in [FILE_CREATED, DATA_WRITTEN] {
                assert!(!is_env_change(Path::new(path), &kind), "{path} {kind:?}");
            }
        }
        assert!(!is_env_change(Path::new("packages"), &FOLDER_CREATED));
        assert!(!is_env_change(
            Path::new("js_runtime/deno"),
            &FOLDER_CREATED
        ));
    }

    /// What the watcher promises when a version appears: at least one
    /// emission, every one of them [`events::VP_ENV_CHANGED`]. How many
    /// depends on how the debouncer cuts the burst into batches.
    fn only_env_changed_at_least_once(emitted: &[String]) -> bool {
        !emitted.is_empty() && emitted.iter().all(|name| name == events::VP_ENV_CHANGED)
    }

    #[test]
    fn one_or_two_env_changed_events_meet_the_guarantee() {
        assert!(only_env_changed_at_least_once(
            &[events::VP_ENV_CHANGED].map(String::from)
        ));
        assert!(
            only_env_changed_at_least_once(&[events::VP_ENV_CHANGED; 2].map(String::from)),
            "a burst the debouncer released in two batches"
        );
    }

    #[test]
    fn silence_or_another_event_breaks_the_guarantee() {
        assert!(
            !only_env_changed_at_least_once(&[]),
            "the watcher stayed silent"
        );
        assert!(
            !only_env_changed_at_least_once(&["vp:other"].map(String::from)),
            "the watcher emitted another event"
        );
        assert!(
            !only_env_changed_at_least_once(
                &[events::VP_ENV_CHANGED, "vp:other"].map(String::from)
            ),
            "the watcher emitted another event beside it"
        );
    }

    #[tokio::test]
    async fn installing_a_version_by_hand_emits_env_changed_at_least_once() {
        let dir = tempfile::tempdir().unwrap();
        let emitted = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = emitted.clone();
        let emitter: EventEmitter = Arc::new(move |name: &str, _payload: serde_json::Value| {
            sink.lock().unwrap().push(name.to_string());
        });
        let _handle = start_env_watcher(emitter, dir.path(), Duration::from_millis(100)).unwrap();

        let family = dir.path().join("package_manager/pnpm");
        std::fs::create_dir_all(family.join("10.34.5/bin")).unwrap();
        std::fs::write(family.join("10.34.5/bin/pnpm"), b"#!/bin/sh").unwrap();
        std::fs::write(family.join("10.34.5.lock"), b"").unwrap();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while emitted.lock().unwrap().is_empty() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let emitted = emitted.lock().unwrap().clone();
        assert!(
            only_env_changed_at_least_once(&emitted),
            "expected at least one {} and nothing else, got {emitted:?}",
            events::VP_ENV_CHANGED
        );
    }
}
