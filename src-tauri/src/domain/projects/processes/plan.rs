use super::server::ProjectServer;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Script(&'static str, String),
    CargoRun,
    GoRun,
}

impl Command {
    pub fn watches(&self, relative: &Path) -> bool {
        match self {
            Self::Script(..) => false,
            Self::CargoRun => {
                ["src", "database/migrations", "database/schema"]
                    .iter()
                    .any(|dir| relative.starts_with(dir))
                    || ["Cargo.toml", "Cargo.lock", ".env"]
                        .iter()
                        .any(|file| relative == Path::new(file))
            }
            Self::GoRun => {
                let ignored = [".git", "node_modules", "target", "vendor"];
                ["go.mod", "go.sum", ".env"]
                    .iter()
                    .any(|file| relative == Path::new(file))
                    || (relative.extension().is_some_and(|ext| ext == "go")
                        && !ignored.iter().any(|dir| relative.starts_with(dir)))
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Process {
    pub name: String,
    pub command: Command,
    pub server: bool,
    /// The script is one Vite command that takes the config of the project, so
    /// the app can start it with [`super::vite::localhost_config`].
    pub vite: bool,
}

/// Exclude shell pipelines, compound commands and one-shot queries before
/// inferring a long-running process from an ordinary frontend script.
pub(super) fn simple_command(script: &str) -> bool {
    !script.contains(['&', '|', ';', '<', '>', '`', '$', '\n', '\r'])
        && !script
            .split_whitespace()
            .any(|word| matches!(word, "--version" | "-v" | "--help" | "-h"))
}

/// Whether `script` starts the development server of Vite.
pub(super) fn starts_vite(script: &str) -> bool {
    if !simple_command(script) {
        return false;
    }
    let mut words = script.split_whitespace();
    match words.next() {
        Some("vite") => !matches!(words.next(), Some("build" | "preview" | "optimize")),
        Some("vp") => words.next() == Some("dev"),
        _ => false,
    }
}

/// Whether an argument added at the end of `script` reaches Vite, and names the
/// only config. A folder given to Vite holds a config of its own.
pub(super) fn takes_a_config(script: &str) -> bool {
    let mut words = script.split_whitespace().skip(1).peekable();
    words.next_if(|word| matches!(*word, "dev" | "serve"));
    let mut after_flag = false;
    starts_vite(script)
        && !script.contains(['(', '%', '#'])
        && words.all(|word| {
            let flag = word.starts_with('-');
            let known = flag || after_flag;
            after_flag = flag && !word.contains('=');
            known
                && word != "--"
                && !["-c", "--config"].contains(&word)
                && !word.starts_with("--config=")
        })
}

pub struct Stack {
    pub processes: Vec<Process>,
    pub install: Option<&'static str>,
}

fn split(
    kind: ProjectServer,
    manifest: &mut serde_json::Value,
) -> serde_json::Result<Vec<Process>> {
    let fallback = match kind {
        ProjectServer::LaravelRust => Command::CargoRun,
        ProjectServer::LaravelGo => Command::GoRun,
        ProjectServer::Php | ProjectServer::Custom => return Ok(Vec::new()),
    };
    let mut scripts: BTreeMap<String, String> = manifest
        .get_mut("scripts")
        .map(|scripts| serde_json::from_value(scripts.take()))
        .transpose()?
        .unwrap_or_default();
    let vite_script = scripts
        .get("dev")
        .filter(|script| starts_vite(script))
        .cloned();
    scripts.retain(|name, body| name.starts_with("dev:") && !body.trim().is_empty());
    let command = match scripts.remove("dev:server") {
        Some(_) => Command::Script("npm", "dev:server".into()),
        None => fallback,
    };
    let mut processes = vec![Process {
        name: "dev:server".into(),
        command,
        server: true,
        vite: false,
    }];
    if let Some(script) = vite_script.filter(|_| !scripts.contains_key("dev:vite")) {
        processes.push(Process {
            name: "dev:vite".into(),
            command: Command::Script("npm", "dev".into()),
            server: false,
            vite: takes_a_config(&script),
        });
    }
    processes.extend(scripts.into_iter().map(|(name, script)| Process {
        command: Command::Script("npm", name.clone()),
        vite: name == "dev:vite" && takes_a_config(&script),
        name,
        server: false,
    }));
    Ok(processes)
}

/// Select the requested tools before deciding whether Node setup is necessary.
/// A direct Cargo or Go server does not depend on the frontend lockfile.
pub fn native(
    root: &Path,
    kind: ProjectServer,
    manual: &[(String, String)],
    target: Option<&str>,
) -> Result<Stack, String> {
    use super::development::{Overrides, dependencies_present, manager, text};
    use crate::domain::services::mode::env_services::{Dialect, lookup};

    let raw = text(&root.join("package.json")).map_err(|_| "Cannot read package.json")?;
    let mut manifest: serde_json::Value =
        serde_json::from_str(raw.as_deref().unwrap_or("{}")).map_err(|e| e.to_string())?;
    if !manifest.is_object() {
        return Err("Expected a JSON object in package.json".into());
    }
    let mut processes = split(kind, &mut manifest).map_err(|e| e.to_string())?;
    processes.retain(|p| target.is_none_or(|name| name == p.name));
    if processes.iter().any(|p| p.name == "dev:queue") {
        let raw =
            text(&root.join(".env")).map_err(|_| "Cannot check the queue connection in .env")?;
        let driver = raw
            .as_deref()
            .and_then(|env| lookup(env, "QUEUE_CONNECTION", Dialect::Laravel));
        if matches!(driver.as_deref(), Some("sync" | "discard")) {
            processes.retain(|p| p.name != "dev:queue");
        }
    }
    let overrides = Overrides::new(manual);
    processes.retain(|p| match &p.command {
        Command::Script(_, script) if !p.server => !overrides.script(script, p.name == "dev:vite"),
        _ => true,
    });
    if target.is_some() && processes.is_empty() {
        return Err("This development process is no longer available".into());
    }
    let mut install = None;
    if processes
        .iter()
        .any(|p| matches!(p.command, Command::Script(..)))
    {
        let selected = manager(root, &manifest)
            .map_err(|_| "Check packageManager and lockfiles in this project")?;
        if !dependencies_present(root, selected) {
            install = Some(selected);
        }
        for process in &mut processes {
            if let Command::Script(owner, _) = &mut process.command {
                *owner = selected;
            }
        }
    }
    Ok(Stack { processes, install })
}

#[cfg(test)]
fn plan(kind: ProjectServer, manifest: Option<&str>) -> serde_json::Result<Vec<Process>> {
    split(kind, &mut serde_json::from_str(manifest.unwrap_or("{}"))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_server_queue_and_vite_without_starting_the_aggregate_script() {
        let manifest = r#"{"scripts":{"dev":"concurrently ...","dev:queue":"go run queue","dev:server":"go run server","dev:vite":"vp dev","build":"vp build"}}"#;
        let plan = plan(ProjectServer::LaravelGo, Some(manifest)).unwrap();
        assert_eq!(plan.len(), 3);
        assert_eq!(plan[0].name, "dev:server");
        assert_eq!(plan[0].command, Command::Script("npm", "dev:server".into()));
        assert!(plan[0].server);
        assert_eq!(plan[1].command, Command::Script("npm", "dev:queue".into()));
        assert_eq!(plan[2].command, Command::Script("npm", "dev:vite".into()));
        assert!(plan[1..].iter().all(|p| !p.server));
    }

    #[test]
    fn only_a_plain_vite_script_takes_the_config_of_the_app() {
        for (script, expected) in [
            ("vp dev", true),
            ("vite", true),
            ("vite dev --host localhost --port=5180", true),
            ("vite serve --force", true),
            ("vite build --watch", false),
            ("vite --config vite.admin.ts", false),
            ("vite --config=vite.admin.ts", false),
            ("vite -c vite.admin.ts", false),
            ("vite frontend", false),
            ("vite --port=5180 frontend", false),
            ("vite & node watch.js", false),
            ("vite --", false),
            ("concurrently \"vite\" \"tsc -w\"", false),
            ("cross-env DEBUG=1 vite", false),
        ] {
            let manifest = serde_json::json!({ "scripts": { "dev:vite": script } }).to_string();
            let plan = plan(ProjectServer::LaravelGo, Some(&manifest)).unwrap();
            assert_eq!(plan[1].vite, expected, "{script}");
            assert!(!plan[0].vite);
        }
        let manifest = r#"{"scripts":{"dev":"vite","dev:queue":"vite"}}"#;
        let plan = plan(ProjectServer::LaravelGo, Some(manifest)).unwrap();
        let vite: Vec<_> = plan.iter().map(|p| (p.name.as_str(), p.vite)).collect();
        assert_eq!(
            vite,
            [
                ("dev:server", false),
                ("dev:vite", true),
                ("dev:queue", false)
            ]
        );
    }

    #[test]
    fn a_vite_only_project_still_has_a_watched_server() {
        let dev = plan(
            ProjectServer::LaravelGo,
            Some(r#"{"scripts":{"dev":"vite --host localhost"}}"#),
        )
        .unwrap();
        assert_eq!(dev.len(), 2);
        assert_eq!(dev[1].name, "dev:vite");
        assert_eq!(dev[1].command, Command::Script("npm", "dev".into()));
        let manifest = r#"{"scripts":{"dev":"vite","dev:vite":"vite"}}"#;
        let rust = plan(ProjectServer::LaravelRust, Some(manifest)).unwrap();
        assert_eq!(rust[0].command, Command::CargoRun);
        assert_eq!(rust[1].command, Command::Script("npm", "dev:vite".into()));
        let go = plan(ProjectServer::LaravelGo, None).unwrap();
        assert_eq!(go[0].command, Command::GoRun);
        assert!(plan(ProjectServer::Php, None).unwrap().is_empty());
    }

    #[test]
    fn only_fallback_commands_restart_for_changes_in_their_source_set() {
        for file in [
            "src/lib.rs",
            "database/migrations/one.sql",
            "database/schema/a.sql",
            "Cargo.toml",
            "Cargo.lock",
            ".env",
        ] {
            assert!(Command::CargoRun.watches(Path::new(file)), "{file}");
        }
        for file in ["main.go", "pkg/app.go", "go.mod", "go.sum", ".env"] {
            assert!(Command::GoRun.watches(Path::new(file)), "{file}");
        }
        for file in [
            "node_modules/demo/file.go",
            "target/build/main.go",
            ".git/hooks/a.go",
            "public/hot",
            "go.mod.bak",
        ] {
            assert!(!Command::GoRun.watches(Path::new(file)), "{file}");
        }
        assert!(!Command::Script("npm", "dev:server".into()).watches(Path::new("src/lib.rs")));
        assert!(!Command::CargoRun.watches(Path::new("src-other/lib.rs")));
    }
}

#[cfg(test)]
mod matrix;
