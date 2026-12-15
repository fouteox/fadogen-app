//! Native Octane watcher (ADR 0018), for the pod of a Container-mode
//! project and for the native Octane server of a native one (ADR 0028).
//!
//! Octane's own `--watch` drives a watcher inside the container, blind on a
//! bind mount: the pod starts Octane without it, and Fadogen watches the
//! project tree natively on the Mac instead, recursive, filtered on the
//! project's `octane.watch` paths, debounced, and drives a graceful
//! `php artisan octane:reload` inside the PHP member through the exec
//! capability of [`PodmanPort`]. The pod's admin port 2019 is never
//! published; the reload rides the existing `podman machine ssh` channel.
//!
//! A native Octane server needs no watcher of its own either: Octane's
//! `--watch` runs a Node process, and the same watcher drives
//! `php artisan octane:reload` on the host instead (ADR 0028).
//!
//! This watcher is DISTINCT from the discovery watcher of
//! `domain::projects::watcher`: that one is non-recursive and deaf to
//! writes. This one only ever runs while the project has Octane enabled and
//! either runs natively, or is switched on in the Container mode; the
//! application layer drops the handle in every other state.

use std::path::{Component, Path};
use std::sync::Arc;
use std::time::Duration;

use notify::{Config, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::watch;

use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::mode::engine::Platform;
use crate::infra::podman::PodmanPort;
use crate::shared::shell::shell_quote;

/// The default `octane.watch` paths of Laravel Octane, used whenever the
/// project's `config/octane.php` does not yield a usable list.
pub const OCTANE_DEFAULT_WATCH: &[&str] = &[
    "app",
    "bootstrap",
    "config/**/*.php",
    "database/**/*.php",
    "public/**/*.php",
    "resources/**/*.php",
    "routes",
    "composer.lock",
    ".env",
];

/// The paths the watcher filters on: the `'watch'` array of the project's
/// `config/octane.php` when it can be read, the Octane defaults otherwise
/// (missing file, unreadable file, no parseable entries), exactly the list
/// Octane's own `--watch` would use.
pub fn octane_watch_paths(project_path: &Path) -> Vec<String> {
    let defaults = || {
        OCTANE_DEFAULT_WATCH
            .iter()
            .map(ToString::to_string)
            .collect()
    };
    let Ok(config) = std::fs::read_to_string(project_path.join("config/octane.php")) else {
        return defaults();
    };
    match parse_watch_entries(&config) {
        Some(entries) if !entries.is_empty() => entries,
        _ => defaults(),
    }
}

/// Extracts the string literals of the `'watch' => [ ... ]` array from the
/// PHP source of `config/octane.php`. Best effort on the stock config
/// shape: `None` when the key is absent or the array cannot be delimited,
/// and dynamic entries (anything but a plain string literal) are skipped.
fn parse_watch_entries(config: &str) -> Option<Vec<String>> {
    let key = config
        .find("'watch'")
        .or_else(|| config.find("\"watch\""))?;
    let after_key = &config[key + "'watch'".len()..];
    let arrow = after_key.find("=>")?;
    let after_arrow = after_key[arrow + 2..].trim_start();
    let body = after_arrow.strip_prefix('[')?;
    let end = body.find(']')?;
    let mut entries = Vec::new();
    let mut rest = &body[..end];
    while let Some(open) = rest.find(['\'', '"']) {
        let quote = rest.as_bytes()[open] as char;
        let literal = &rest[open + 1..];
        let close = literal.find(quote)?;
        entries.push(literal[..close].to_string());
        rest = &literal[close + 1..];
    }
    Some(entries)
}

/// Whether the project declares laravel/octane in its `composer.json`
/// (`require` or `require-dev`): the toggle refuses to enable Octane
/// without it, `octane:start` would restart-loop the PHP member (review
/// of PR #64). Same best-effort read as the Symfony detection; a missing
/// or unreadable manifest reads as absent, refusing conservatively.
pub fn octane_dependency_declared(project_path: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(project_path.join("composer.json")) else {
        return false;
    };
    let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return false;
    };
    ["require", "require-dev"].iter().any(|section| {
        manifest
            .get(section)
            .and_then(|dependencies| dependencies.get("laravel/octane"))
            .is_some()
    })
}

/// Whether a path, relative to the project root, falls under one of the
/// watch entries. A plain entry covers itself and everything below it; an
/// entry with glob metacharacters (`*`, `?`) is matched segment-wise, `**`
/// spanning any number of segments. The entries are written with `/`, so
/// the path is rebuilt from its components and joined with `/`, whatever
/// the platform's separator; a component that is not a plain UTF-8 name
/// matches nothing.
pub(crate) fn is_watched(entries: &[String], relative: &Path) -> bool {
    let Some(segments) = relative
        .components()
        .map(|component| match component {
            Component::Normal(segment) => segment.to_str(),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let path = segments.join("/");
    entries.iter().any(|entry| {
        if entry.contains(['*', '?']) {
            glob_match(entry, &path)
        } else {
            path == *entry
                || path
                    .strip_prefix(entry.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        }
    })
}

/// Segment-wise glob match: `**` spans any number of segments, `*` and `?`
/// match within one segment (any run of characters, one character).
fn glob_match(pattern: &str, path: &str) -> bool {
    fn segments_match(pattern: &[&str], path: &[&str]) -> bool {
        match pattern.split_first() {
            None => path.is_empty(),
            Some((&"**", rest)) => (0..=path.len()).any(|skip| segments_match(rest, &path[skip..])),
            Some((first, rest)) => match path.split_first() {
                Some((segment, tail)) => {
                    segment_match(first, segment) && segments_match(rest, tail)
                }
                None => false,
            },
        }
    }
    fn segment_match(pattern: &str, segment: &str) -> bool {
        let pattern: Vec<char> = pattern.chars().collect();
        let segment: Vec<char> = segment.chars().collect();
        chars_match(&pattern, &segment)
    }
    fn chars_match(pattern: &[char], segment: &[char]) -> bool {
        match pattern.split_first() {
            None => segment.is_empty(),
            Some(('*', rest)) => {
                (0..=segment.len()).any(|skip| chars_match(rest, &segment[skip..]))
            }
            Some(('?', rest)) => segment
                .split_first()
                .is_some_and(|(_, tail)| chars_match(rest, tail)),
            Some((c, rest)) => segment
                .split_first()
                .is_some_and(|(s, tail)| s == c && chars_match(rest, tail)),
        }
    }
    let pattern: Vec<&str> = pattern.split('/').collect();
    let path: Vec<&str> = path.split('/').collect();
    segments_match(&pattern, &path)
}

/// Gracefully reloads the Octane workers of the project's PHP member:
/// `php artisan octane:reload` through the exec capability, ~120 ms
/// round-trip, the reload itself riding the admin API of the Caddy local to
/// the pod (port 2019, never published). artisan is addressed absolutely,
/// the container starts in the image workdir, not the mounted tree, and
/// shell-quoted: the remote shell re-splits the joined argv. `platform` is
/// the one the member Unit was built for.
pub async fn reload_octane(
    podman: &impl PodmanPort,
    platform: Platform,
    slug: &str,
    project_path: &Path,
) -> Result<()> {
    let container = format!("fadogen-{slug}-php");
    // The file the member started Octane on: the tree under the name the
    // platform gives it where the Engine runs, read from the source the
    // member Unit reads.
    let artisan = shell_quote(&format!("{}/artisan", platform.machine_path(project_path)?));
    let output = podman
        .exec(&container, &["php", &artisan, "octane:reload"])
        .await
        .map_err(crate::domain::services::mode::machine::unavailable)?;
    if output.success() {
        Ok(())
    } else {
        Err(ServiceError::InitFailed(format!(
            "octane:reload in {container} failed: {}",
            output.stderr.trim()
        )))
    }
}

/// The reload gesture a watcher drives, wired by the caller over its
/// concrete Podman handle (the same shape as the discovery watcher's
/// `DeletedProjectCleanup`): the trait's futures carry no `Send` guarantee,
/// while the spawned loop needs one, the closure over a concrete type does.
pub type OctaneReload = Arc<
    dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send>>
        + Send
        + Sync,
>;

/// Which server the reloads of a watcher reach: the PHP member of the
/// project's pod, or the project's native Octane server (ADR 0028).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OctaneServer {
    Pod,
    Native,
}

/// A running Octane watcher. Dropping it stops the filesystem watcher and
/// the reload task.
pub struct OctaneWatcherHandle {
    _watcher: RecommendedWatcher,
    task: tokio::task::JoinHandle<()>,
    /// The server its reloads reach, the pod's unless [`Self::serving`]
    /// says otherwise: a project that changes mode needs another watcher.
    server: OctaneServer,
    /// The watch entries the running callback filters on, shared with it:
    /// the callback refreshes them itself when `config/octane.php` changes
    /// (review of PR #64), and the reconciliation compares them to a fresh
    /// read as a backstop. `parking_lot`: read and written from the
    /// watcher's synchronous callback thread.
    watch_entries: Arc<parking_lot::RwLock<Vec<String>>>,
}

impl OctaneWatcherHandle {
    /// The entries the callback currently filters on.
    pub fn watch_entries(&self) -> Vec<String> {
        self.watch_entries.read().clone()
    }

    /// Names the server the reloads reach.
    pub fn serving(mut self, server: OctaneServer) -> Self {
        self.server = server;
        self
    }

    /// The server the reloads reach.
    pub fn server(&self) -> OctaneServer {
        self.server
    }
}

impl Drop for OctaneWatcherHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Starts the native Octane watcher for one project: the whole tree watched
/// recursively (one FSEvents stream), events filtered on the project's
/// `octane.watch` entries, debounced by `debounce`, each surviving burst
/// driving ONE `octane:reload`. Must run inside a Tokio runtime; reload
/// failures are logged, the watcher keeps running.
pub fn start_octane_watcher(
    reload: OctaneReload,
    slug: String,
    project_path: &Path,
    debounce: Duration,
) -> Result<OctaneWatcherHandle> {
    let entries = Arc::new(parking_lot::RwLock::new(octane_watch_paths(project_path)));
    let watch_entries = entries.clone();
    // notify reports every event under the path given to `watch`, symlinks
    // left unresolved, so the filter compares against that same path.
    // Only the most recent change matters, even while a reload is in flight.
    let config_path = project_path.join("config/octane.php");
    let filter_root = project_path.to_owned();
    let (watcher, task) = watch_project(reload, slug, project_path, debounce, move |event| {
        if event.paths.contains(&config_path) {
            *entries.write() = octane_watch_paths(&filter_root);
        }
        let current = entries.read();
        event.paths.iter().any(|path| {
            path.strip_prefix(&filter_root)
                .is_ok_and(|relative| is_watched(&current, relative))
        })
    })?;

    Ok(OctaneWatcherHandle {
        _watcher: watcher,
        task,
        server: OctaneServer::Pod,
        watch_entries,
    })
}

pub(crate) fn watch_project(
    reload: OctaneReload,
    slug: String,
    project_path: &Path,
    debounce: Duration,
    matches: impl Fn(&notify::Event) -> bool + Send + 'static,
) -> Result<(RecommendedWatcher, tokio::task::JoinHandle<()>)> {
    let (tx, rx) = watch::channel(());
    let filter_root = project_path.to_path_buf();
    let callback = move |result: notify::Result<notify::Event>| {
        let event = match result {
            Ok(event) => event,
            Err(error) => {
                log::warn!(
                    "[Project] Watch of {} failed: {error}",
                    filter_root.display()
                );
                return;
            }
        };
        if matches(&event) {
            // The receiver closes when the watcher is dropped.
            let _ = tx.send(());
        }
    };
    let config = Config::default().with_event_kinds(EventKindMask::CORE);
    let mut watcher = RecommendedWatcher::new(callback, config)
        .map_err(|e| ServiceError::InitFailed(format!("project watcher of {slug}: {e}")))?;
    watcher
        .watch(project_path, RecursiveMode::Recursive)
        .map_err(|e| ServiceError::InitFailed(format!("project watcher of {slug}: {e}")))?;

    let task = tokio::spawn(run_reload_loop(reload, slug, rx, debounce));

    Ok((watcher, task))
}

async fn run_reload_loop(
    reload: OctaneReload,
    slug: String,
    mut rx: watch::Receiver<()>,
    debounce: Duration,
) {
    while rx.changed().await.is_ok() {
        // Use one quiet window for the whole project, regardless of which file changed.
        while let Ok(change) = tokio::time::timeout(debounce, rx.changed()).await {
            if change.is_err() {
                return;
            }
        }
        if let Err(e) = reload().await {
            log::warn!("[Project] Reload of {slug} failed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use crate::infra::podman::CommandOutput;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman};

    #[tokio::test(start_paused = true)]
    async fn adjacent_backend_batches_wait_for_one_quiet_window() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let reload: OctaneReload = {
            let calls = calls.clone();
            Arc::new(move || {
                calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Ok(()) })
            })
        };
        let (tx, rx) = watch::channel(());
        let task = tokio::spawn(run_reload_loop(
            reload,
            "test".into(),
            rx,
            Duration::from_millis(200),
        ));
        tx.send(()).unwrap();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(50)).await;
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "a backend batch is not a complete burst"
        );
        tx.send(()).unwrap();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(199)).await;
        tokio::task::yield_now().await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        tokio::time::advance(Duration::from_millis(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        tx.send(()).unwrap();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(200)).await;
        tokio::task::yield_now().await;
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "a separate burst still reloads"
        );
        tx.send(()).unwrap();
        tokio::task::yield_now().await;
        drop(tx);
        task.await.unwrap();
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "closing the watcher cancels pending reloads"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn saves_during_a_slow_reload_trigger_one_follow_up() {
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let reload: OctaneReload = {
            let started = started.clone();
            let release = release.clone();
            Arc::new(move || {
                started.notify_one();
                let release = release.clone();
                Box::pin(async move {
                    release.notified().await;
                    Ok(())
                })
            })
        };
        let (tx, rx) = watch::channel(());
        let window = Duration::from_millis(200);
        let task = tokio::spawn(run_reload_loop(reload, "test".into(), rx, window));
        tx.send(()).unwrap();
        tokio::time::timeout(window * 2, started.notified())
            .await
            .unwrap();
        for _ in 0..1_000 {
            tx.send(()).unwrap();
        }
        release.notify_one();
        tokio::time::timeout(window * 2, started.notified())
            .await
            .unwrap();
        release.notify_one();
        assert!(
            tokio::time::timeout(window * 2, started.notified())
                .await
                .is_err()
        );
        drop(tx);
        task.await.unwrap();
    }

    fn ok() -> CommandOutput {
        CommandOutput {
            code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
        }
    }

    #[tokio::test]
    async fn reload_execs_artisan_octane_reload_in_the_php_member() {
        // The exact remote sequence (ADR 0018): one podman exec against the
        // fadogen-<slug>-php member, artisan addressed absolutely and quoted
        // for the remote shell re-split (the realistic macOS path carries a
        // space).
        let podman = ScriptedPodman::new().ssh_output(ok());

        reload_octane(
            &podman,
            Platform::MACOS_ARM64,
            "myapp",
            Path::new("/Users/dev/My Projects/myapp"),
        )
        .await
        .expect("reload succeeds");

        assert_eq!(
            podman.calls(),
            vec![PodmanCall::ssh(&[
                "podman",
                "exec",
                "fadogen-myapp-php",
                "php",
                "'/Users/dev/My Projects/myapp/artisan'",
                "octane:reload",
            ])]
        );
    }

    #[tokio::test]
    async fn reload_addresses_artisan_under_the_name_the_member_mounts_the_tree_at() {
        // The member of a Windows project mounts the tree under its WSL
        // name and starts Octane on the artisan of that mount: the reload
        // addresses the same file, never the Windows path (ADR 0014).
        let windows = Platform {
            os: "windows",
            arch: "x86_64",
        };
        let podman = ScriptedPodman::new().ssh_output(ok());

        reload_octane(
            &podman,
            windows,
            "myapp",
            Path::new(r"D:\a\My Projects\myapp"),
        )
        .await
        .expect("reload succeeds");

        assert_eq!(
            podman.calls(),
            vec![PodmanCall::ssh(&[
                "podman",
                "exec",
                "fadogen-myapp-php",
                "php",
                "'/mnt/d/a/My Projects/myapp/artisan'",
                "octane:reload",
            ])]
        );
    }

    #[tokio::test]
    async fn a_failed_reload_surfaces_the_stderr() {
        let podman = ScriptedPodman::new().ssh_output(CommandOutput {
            code: Some(1),
            stdout: String::new(),
            stderr: "InvalidArgumentException: Octane is not running.\n".into(),
        });

        let error = reload_octane(
            &podman,
            Platform::MACOS_ARM64,
            "myapp",
            Path::new("/Users/dev/myapp"),
        )
        .await
        .expect_err("non-zero exit is a failure");
        assert!(
            error.to_string().contains("Octane is not running"),
            "stderr must travel in the error, got: {error}"
        );
    }

    #[test]
    fn watch_paths_default_to_the_octane_list_without_a_config() {
        let dir = tempfile::tempdir().expect("temp dir");
        let paths = octane_watch_paths(dir.path());
        assert_eq!(paths, OCTANE_DEFAULT_WATCH);
    }

    #[test]
    fn watch_paths_come_from_the_projects_octane_config() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(dir.path().join("config")).expect("mkdir config");
        std::fs::write(
            dir.path().join("config/octane.php"),
            r#"<?php

return [
    'server' => env('OCTANE_SERVER', 'frankenphp'),

    'watch' => [
        'app',
        "modules/**/*.php",
        '.env',
    ],
];
"#,
        )
        .expect("write octane config");

        let paths = octane_watch_paths(dir.path());
        assert_eq!(paths, vec!["app", "modules/**/*.php", ".env"]);
    }

    #[test]
    fn an_unparseable_watch_key_falls_back_to_the_defaults() {
        // A config carrying no usable 'watch' entries (absent key, or an
        // empty/dynamic array) watches what Octane itself would by default:
        // silently watching nothing would strand the reload.
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(dir.path().join("config")).expect("mkdir config");
        std::fs::write(
            dir.path().join("config/octane.php"),
            "<?php return ['server' => 'frankenphp'];\n",
        )
        .expect("write octane config");

        assert_eq!(octane_watch_paths(dir.path()), OCTANE_DEFAULT_WATCH);
    }

    #[test]
    fn octane_dependency_is_read_from_composer_json() {
        // The toggle refuses to enable Octane without laravel/octane in the
        // manifest: octane:start would restart-loop the PHP member (review
        // of PR #64). require and require-dev both count; a missing or
        // unreadable manifest reads as absent, refusing conservatively.
        let dir = tempfile::tempdir().expect("temp dir");
        assert!(!octane_dependency_declared(dir.path()));

        std::fs::write(
            dir.path().join("composer.json"),
            r#"{"require": {"php": "^8.4", "laravel/framework": "^12.0"}}"#,
        )
        .expect("write composer.json");
        assert!(!octane_dependency_declared(dir.path()));

        std::fs::write(
            dir.path().join("composer.json"),
            r#"{"require": {"laravel/octane": "^2.11"}}"#,
        )
        .expect("write composer.json");
        assert!(octane_dependency_declared(dir.path()));

        std::fs::write(
            dir.path().join("composer.json"),
            r#"{"require-dev": {"laravel/octane": "^2.11"}}"#,
        )
        .expect("write composer.json");
        assert!(octane_dependency_declared(dir.path()));

        std::fs::write(dir.path().join("composer.json"), "not json").expect("write composer.json");
        assert!(!octane_dependency_declared(dir.path()));
    }

    #[test]
    fn the_handle_remembers_the_entries_it_filters_on() {
        // The reconciliation compares a fresh octane_watch_paths read to
        // what the running watcher captured, and rebuilds it on a change:
        // an edited config/octane.php must not leave the callback filtering
        // on the stale list forever (review of PR #64).
        let dir = tempfile::tempdir().expect("temp dir");
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let _guard = runtime.enter();
        let reload: OctaneReload = Arc::new(|| Box::pin(async { Ok(()) }));
        let handle = start_octane_watcher(
            reload,
            "myapp".into(),
            dir.path(),
            Duration::from_millis(200),
        )
        .expect("watcher starts");
        assert_eq!(handle.watch_entries(), OCTANE_DEFAULT_WATCH);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_edited_watch_config_refreshes_the_running_filter() {
        // The watcher sees every event of the tree and refreshes its OWN
        // filter when config/octane.php changes: a newly added watch path
        // must drive reloads without waiting for an unrelated gesture to
        // rebuild the watcher (review of PR #64).
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(dir.path().join("config")).expect("mkdir config");
        std::fs::create_dir(dir.path().join("modules")).expect("mkdir modules");

        let reloads = Arc::new(AtomicUsize::new(0));
        let reload: OctaneReload = {
            let reloads = reloads.clone();
            Arc::new(move || {
                let reloads = reloads.clone();
                Box::pin(async move {
                    reloads.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
            })
        };
        let handle = start_octane_watcher(
            reload,
            "myapp".into(),
            dir.path(),
            Duration::from_millis(200),
        )
        .expect("watcher starts");

        // Under the default list, modules/ is silent.
        std::fs::write(dir.path().join("modules/Thing.php"), "<?php\n").expect("write module");
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(reloads.load(Ordering::SeqCst), 0);

        // Editing config/octane.php refreshes the live filter.
        std::fs::write(
            dir.path().join("config/octane.php"),
            "<?php return ['watch' => ['modules']];\n",
        )
        .expect("write octane config");
        for _ in 0..100 {
            if handle.watch_entries() == ["modules"] {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(handle.watch_entries(), ["modules"]);

        // A save under the newly watched path now drives a reload.
        let base = reloads.load(Ordering::SeqCst);
        std::fs::write(dir.path().join("modules/Other.php"), "<?php\n").expect("write module");
        for _ in 0..100 {
            if reloads.load(Ordering::SeqCst) > base {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(reloads.load(Ordering::SeqCst) > base);
        drop(handle);
    }

    /// A path relative to the project root, built from its segments with
    /// the platform's own separator, as the watcher receives it.
    fn relative(path: &str) -> PathBuf {
        path.split('/').collect()
    }

    #[test]
    fn watch_filter_matches_directories_globs_and_files() {
        let entries: Vec<String> = OCTANE_DEFAULT_WATCH.iter().map(|s| s.to_string()).collect();
        let watched = |path: &str| is_watched(&entries, &relative(path));

        // A directory entry covers everything below it.
        assert!(watched("app/Models/User.php"));
        assert!(watched("routes/web.php"));
        // A glob entry filters on the extension, at any depth.
        assert!(watched("config/app.php"));
        assert!(watched("resources/views/welcome.blade.php"));
        assert!(!watched("config/notes.txt"));
        // Plain files match exactly.
        assert!(watched(".env"));
        assert!(watched("composer.lock"));
        // Everything else stays silent: the runtime writes of storage/ must
        // never drive a reload.
        assert!(!watched("storage/logs/laravel.log"));
        assert!(!watched("vendor/autoload.php"));
        assert!(!watched("composer.json"));
        // A sibling whose name merely starts with an entry is not covered.
        assert!(!watched("application/kernel.php"));
    }

    /// Polls the scripted double until `expected` reload calls are recorded,
    /// or panics after five seconds: FSEvents delivery plus the debounce
    /// window make fixed sleeps flaky in both directions.
    async fn wait_for_calls(podman: &ScriptedPodman, expected: usize) {
        for _ in 0..100 {
            if podman.calls().len() >= expected {
                assert_eq!(podman.calls().len(), expected);
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "expected {expected} reload calls, saw {} in time",
            podman.calls().len()
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_edit_to_an_existing_file_reloads() {
        // Saving a file that already exists changes no directory entry, so
        // only the file's own path can match. Under Windows that path is
        // `routes\web.php`, which entries written with `/` must still cover,
        // through a directory entry and through a glob (#513).
        use std::io::Write;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(dir.path().join("routes")).expect("mkdir routes");
        std::fs::create_dir(dir.path().join("config")).expect("mkdir config");
        std::fs::write(dir.path().join("routes/web.php"), "<?php\n").expect("write routes");
        std::fs::write(dir.path().join("config/app.php"), "<?php\n").expect("write config");

        let reloads = Arc::new(AtomicUsize::new(0));
        let reload: OctaneReload = {
            let reloads = reloads.clone();
            Arc::new(move || {
                let reloads = reloads.clone();
                Box::pin(async move {
                    reloads.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
            })
        };
        let handle = start_octane_watcher(
            reload,
            "myapp".into(),
            dir.path(),
            Duration::from_millis(200),
        )
        .expect("watcher starts");

        for file in ["routes/web.php", "config/app.php"] {
            // A backend may still deliver the writes made just before the
            // watch began: they settle first, and only the edit counts.
            tokio::time::sleep(Duration::from_millis(600)).await;
            let base = reloads.load(Ordering::SeqCst);
            std::fs::OpenOptions::new()
                .append(true)
                .open(dir.path().join(file))
                .and_then(|mut opened| opened.write_all(b"// edited\n"))
                .expect("append to the existing file");
            for _ in 0..100 {
                if reloads.load(Ordering::SeqCst) > base {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(
                reloads.load(Ordering::SeqCst) > base,
                "an edit to {file} drives a reload"
            );
        }
        drop(handle);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_burst_of_saves_drives_one_reload_and_unwatched_writes_none() {
        // The issue's criterion: one reload per burst of saves, no watcher
        // activity outside the watched paths. Scripted with more outputs
        // than legitimate reloads so an excess exec panics the loop and
        // shows up as an extra recorded call.
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(dir.path().join("app")).expect("mkdir app");
        std::fs::create_dir_all(dir.path().join("storage/logs")).expect("mkdir storage");

        let podman = Arc::new(
            ScriptedPodman::new()
                .ssh_output(ok())
                .ssh_output(ok())
                .ssh_output(ok()),
        );
        let reload: OctaneReload = {
            let podman = podman.clone();
            let root = dir.path().to_path_buf();
            Arc::new(move || {
                let podman = podman.clone();
                let root = root.clone();
                Box::pin(async move {
                    reload_octane(&*podman, Platform::MACOS_ARM64, "myapp", &root).await
                })
            })
        };
        let handle = start_octane_watcher(
            reload,
            "myapp".into(),
            dir.path(),
            Duration::from_millis(200),
        )
        .expect("watcher starts");

        // A burst of saves within the debounce window: ONE reload.
        for i in 0..3 {
            std::fs::write(dir.path().join(format!("app/File{i}.php")), "<?php\n")
                .expect("write watched file");
        }
        wait_for_calls(&podman, 1).await;
        // The window closes with no further write: still one.
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(podman.calls().len(), 1);

        // An unwatched write drives nothing.
        std::fs::write(dir.path().join("storage/logs/laravel.log"), "line\n")
            .expect("write unwatched file");
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(podman.calls().len(), 1);

        // A later save is its own burst: a second reload.
        std::fs::write(dir.path().join("app/Later.php"), "<?php\n").expect("write watched file");
        wait_for_calls(&podman, 2).await;

        // Dropping the handle stops the watcher: no activity after it.
        drop(handle);
        std::fs::write(dir.path().join("app/AfterDrop.php"), "<?php\n").expect("write after drop");
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(podman.calls().len(), 2);
    }
}
