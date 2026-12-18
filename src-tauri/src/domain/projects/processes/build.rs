//! Keep the current build independently of the bounded journal. A new process
//! gets a new observer so late output from a stopped child cannot change it.
use super::{Captured, Command, Status};
use crate::domain::services::core::supervised::LineFilter;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, serde::Serialize, specta::Type)]
pub struct BuildProgress {
    done: u32,
    total: u32,
}

#[derive(Clone, Debug, serde::Serialize, specta::Type)]
pub struct BuildProblem {
    message: String,
    location: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectBuild {
    started_at: f64,
    activity: Option<String>,
    progress: Option<BuildProgress>,
    duration: Option<String>,
    problem: Option<BuildProblem>,
    errors: u32,
    watching: bool,
}

pub(super) struct Tracker {
    snapshot: ProjectBuild,
    start: Instant,
    direct_go: bool,
    serving: bool,
}

impl Tracker {
    fn new(direct_go: bool) -> Self {
        Self {
            snapshot: ProjectBuild {
                started_at: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs_f64()
                    * 1000.0,
                activity: direct_go.then(String::new),
                ..Default::default()
            },
            direct_go,
            start: Instant::now(),
            serving: false,
        }
    }

    pub fn view(&self, status: &Status, project_watcher: bool) -> ProjectBuild {
        let mut build = self.snapshot.clone();
        // Air and nodemon can wait for edits while the child is alive.
        // After it exits, only the supervisor can rebuild on save.
        build.watching = match status {
            Status::Exited { .. } => project_watcher && build.problem.is_some(),
            Status::Stopped => false,
            _ => build.watching,
        };
        build
    }

    pub fn ready(&mut self) {
        self.serving = true;
        self.snapshot.activity = None;
        self.snapshot.progress = None;
        self.snapshot.problem = None;
        self.snapshot.watching = false;
        self.snapshot.errors = 0;
    }

    fn observe(&mut self, raw: &str, stderr: bool) -> bool {
        let clean = without_color(raw);
        let line = clean.trim();
        let line = line
            .strip_prefix('[')
            .and_then(|text| text.split_once("] "))
            .filter(|(time, _)| {
                time.len() == 8
                    && time
                        .as_bytes()
                        .iter()
                        .all(|b| b.is_ascii_digit() || *b == b':')
            })
            .map_or(line, |(_, message)| message);
        // These are boundaries emitted by Air and nodemon, not by a new child
        // of the supervisor. They must also reset the clock after a failed build.
        if line == "building..."
            || line.starts_with("[nodemon] restarting")
            || line.starts_with("[nodemon] starting ")
        {
            *self = Self::new(false);
            if line == "building..." {
                self.snapshot.activity = Some(String::new());
            }
            return true;
        }
        let build = &mut self.snapshot;
        if line.starts_with("[nodemon] app crashed") || line.starts_with("failed to build, error:")
        {
            build.watching = true;
            return true;
        }
        if self.serving {
            return true;
        }
        if let Some((counts, task)) = cargo_progress(line) {
            if build.problem.is_none() {
                build.activity = Some(task.to_owned());
                build.progress = (counts.total > counts.done).then_some(counts);
            }
            return false;
        }
        if let Some(name) = line.strip_prefix("Compiling ") {
            build.activity = Some(name.to_owned());
        } else if let Some((_, duration)) = line
            .strip_prefix("Finished ")
            .and_then(|rest| rest.rsplit_once(" in "))
        {
            build.duration = Some(duration.to_owned());
            self.ready();
        } else if line == "running..." {
            if build.activity.is_some() {
                build.duration = Some(format!("{:.1}s", self.start.elapsed().as_secs_f64()));
            }
            self.ready();
        } else if line.starts_with("Running `") {
            self.ready();
        } else if let Some(problem) = diagnostic(line) {
            if build.problem.is_none() || !problem.message.starts_with("could not compile ") {
                build.errors = build.errors.saturating_add(1);
            }
            build.problem.get_or_insert(problem);
            build.activity = None;
            build.progress = None;
        } else if let Some(problem) = &mut build.problem {
            if build.errors == 1 && problem.location.is_none() {
                problem.location = line.strip_prefix("--> ").map(str::to_owned);
            }
        } else if self.direct_go
            && stderr
            && !line.is_empty()
            && line
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/.-_~".contains(&b))
        {
            // Go's verbose output lists only packages actually compiled. Cached
            // dependencies and module traversal do not supply a reliable total.
            // An application can write a similar word just before its port opens.
            // Retain these lines so the journal never loses a diagnostic.
            build.activity = Some(line.to_owned());
        }
        true
    }
}

fn without_color(mut line: &str) -> std::borrow::Cow<'_, str> {
    if !line.contains("\x1b[") {
        return line.into();
    }
    let mut text = String::new();
    while let Some((prefix, rest)) = line.split_once("\x1b[") {
        text.push_str(prefix);
        line = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == ';');
        line = line.strip_prefix('m').unwrap_or(line);
    }
    text.push_str(line);
    text.into()
}

fn cargo_progress(line: &str) -> Option<(BuildProgress, &str)> {
    let (_, tail) = line.strip_prefix("Building [")?.split_once(']')?;
    let (counts, task) = tail.trim().split_once(':').unwrap_or((tail.trim(), ""));
    let (done, total) = counts.split_once('/')?;
    Some((
        BuildProgress {
            done: done.parse().ok()?,
            total: total.parse().ok()?,
        },
        task.trim(),
    ))
}

fn diagnostic(line: &str) -> Option<BuildProblem> {
    if let Some((code, message)) = line.split_once(": ")
        && (code == "error" || code.starts_with("error[") && code.ends_with(']'))
    {
        return Some(BuildProblem {
            message: message.into(),
            location: None,
        });
    }
    let (location, message) = line.split_once(": ")?;
    let (_, position) = location.rsplit_once(".go:")?;
    if !position
        .split(':')
        .all(|number| number.parse::<u32>().is_ok())
    {
        return None;
    }
    Some(BuildProblem {
        message: message.into(),
        location: Some(location.into()),
    })
}

pub(super) type Monitor = Arc<Mutex<Tracker>>;

pub(super) fn spawn(
    cmd: &mut Command,
    id: &str,
    name: &str,
) -> std::io::Result<(Captured, Option<Monitor>)> {
    let monitor = (name == "dev:server")
        .then(|| Arc::new(Mutex::new(Tracker::new(cmd.get_program() == "go"))));
    let filter = monitor.clone().map(|tracker| -> LineFilter {
        Arc::new(move |line, stderr| tracker.lock().observe(line, stderr))
    });
    let captured = Captured::spawn_filtered(cmd, format!("[{id}/{name}]"), filter)?;
    Ok((captured, monitor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_updates_stay_out_of_the_log_and_survive_log_rotation() {
        let mut build = Tracker::new(false);
        assert!(build.observe("   Compiling app v1.2.0", true));
        assert!(!build.observe("    Building [===>    ] 7/40: app(bin)     ", true));
        for _ in 0..50 {
            build.observe("warning: demo", true);
        }
        assert_eq!(build.snapshot.activity.as_deref(), Some("app(bin)"));
        let progress = build.snapshot.progress.as_ref().unwrap();
        assert_eq!((progress.done, progress.total), (7, 40));
        assert!(build.observe("    Finished `dev` profile in 13.1s", true));
        build.observe("     Running `target/debug/app`", true);
        assert_eq!(build.snapshot.duration.as_deref(), Some("13.1s"));
        assert!(build.snapshot.progress.is_none() && build.snapshot.activity.is_none());
        build.observe("error: an ordinary runtime message", true);
        assert!(build.snapshot.problem.is_none());
    }

    #[test]
    fn only_a_live_watcher_can_retry_a_failed_build_on_save() {
        let exited = Status::Exited {
            reason: "exit 1".into(),
        };
        let mut build = Tracker::new(true);
        assert!(!build.view(&exited, true).watching);
        build.observe("main.go:17:8: undefined: server", true);
        assert!(build.view(&exited, true).watching);
        assert!(!build.view(&exited, false).watching);
        assert!(!build.view(&Status::Starting, true).watching);
        build.observe("failed to build, error: exit status 1", false);
        assert!(build.view(&Status::Starting, false).watching);
        assert!(!build.view(&exited, false).watching);
        assert!(!build.view(&Status::Stopped, false).watching);
    }

    #[test]
    fn first_error_survives_summary_and_watcher_resets_the_attempt() {
        let mut build = Tracker::new(false);
        build.observe("Building [===> ] 2/8: app", true);
        build.observe("\x1b[31merror[E0308]\x1b[0m: mismatched types", true);
        build.observe("  --> src/main.rs:41:3", true);
        build.observe("error[E0425]: cannot find value", true);
        build.observe("error: could not compile app", true);
        build.observe("[nodemon] app crashed - waiting for file changes", false);
        assert!(build.snapshot.watching && build.snapshot.progress.is_none());
        assert_eq!(build.snapshot.errors, 2);
        let problem = build.snapshot.problem.as_ref().unwrap();
        assert_eq!(problem.message, "mismatched types");
        assert_eq!(problem.location.as_deref(), Some("src/main.rs:41:3"));
        build.snapshot.started_at = 0.0;
        build.observe("[nodemon] restarting due to changes...", false);
        assert!(build.snapshot.started_at > 0.0);
        assert!(!build.snapshot.watching && build.snapshot.problem.is_none());
        assert_eq!(build.snapshot.errors, 0);
        assert!(!build.observe("Building [====] 4/4", true));
        assert!(build.snapshot.progress.is_none());
    }

    #[test]
    fn go_reports_actual_packages_and_air_signals_without_an_invented_total() {
        let mut build = Tracker::new(true);
        assert!(build.observe("example.com/hello", true));
        assert_eq!(
            build.snapshot.activity.as_deref(),
            Some("example.com/hello")
        );
        assert!(build.snapshot.progress.is_none());
        build.ready();
        assert!(build.observe("hello", true));
        assert!(build.snapshot.activity.is_none());
        let mut air = Tracker::new(false);
        air.observe("\x1b[33m[16:12:07] building...\x1b[0m", false);
        assert!(air.snapshot.activity.is_some());
        air.observe(r".\main.go:17:8: undefined: server", true);
        let problem = air.snapshot.problem.as_ref().unwrap();
        assert_eq!(problem.message, "undefined: server");
        assert_eq!(problem.location.as_deref(), Some(r".\main.go:17:8"));
        air.observe("building...", false);
        air.observe("running...", false);
        assert!(air.snapshot.problem.is_none() && air.snapshot.activity.is_none());
        assert!(air.snapshot.duration.is_some());
    }
}
