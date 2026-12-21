use super::super::plan::{simple_command, starts_vite, takes_a_config};
use super::*;
use serde_json::Value;

pub(in super::super) fn manager(
    root: &Path,
    pkg: &Value,
) -> Result<&'static str, DevelopmentIssue> {
    let choices = [
        ("npm", &["package-lock.json", "npm-shrinkwrap.json"][..]),
        ("pnpm", &["pnpm-lock.yaml"][..]),
        ("yarn", &["yarn.lock"][..]),
        ("bun", &["bun.lock", "bun.lockb"][..]),
    ];
    if let Some(value) = pkg.get("packageManager") {
        let declared = value
            .as_str()
            .ok_or(InvalidPackage)?
            .split('@')
            .next()
            .unwrap_or("");
        return choices
            .into_iter()
            .map(|(name, _)| name)
            .find(|name| *name == declared)
            .ok_or(AmbiguousManager);
    }
    let mut managers = choices
        .into_iter()
        .filter(|(_, files)| files.iter().any(|f| root.join(f).is_file()));
    let name = managers.next().map_or("npm", |(name, _)| name);
    if managers.next().is_some() {
        return Err(AmbiguousManager);
    }
    Ok(name)
}

pub(in super::super) fn dependencies_present(root: &Path, manager: &str) -> bool {
    root.join("node_modules").is_dir() || manager == "yarn" && root.join(".pnp.cjs").is_file()
}

// Only known, long-running scripts qualify. Never run an aggregate like
// concurrently, a build or a second PHP server on the user's behalf.
fn frontend(script: &str) -> Option<&'static str> {
    if starts_vite(script) {
        return Some("dev:vite");
    }
    if !simple_command(script) {
        return None;
    }
    let mut words = script.split_whitespace();
    let command = words.next()?;
    match (command, words.next()) {
        ("mix" | "encore", Some("watch"))
        | ("webpack", Some("serve" | "watch"))
        | ("webpack-dev-server", _) => Some("dev:assets"),
        ("tailwindcss" | "webpack" | "mix" | "encore", _)
            if script
                .split_whitespace()
                .any(|v| matches!(v, "--watch" | "-w" | "--watch=always")) =>
        {
            Some("dev:assets")
        }
        _ => None,
    }
}

pub(super) fn detect(root: &Path, result: &mut Detected) -> Result<(), DevelopmentIssue> {
    let Some(raw) = text(&root.join("package.json"))? else {
        return Ok(());
    };
    let pkg: Value = serde_json::from_str(&raw).map_err(|_| InvalidPackage)?;
    if !pkg.is_object() {
        return Err(InvalidPackage);
    }
    let Some(scripts) = pkg.get("scripts") else {
        return Ok(());
    };
    let scripts = scripts.as_object().ok_or(InvalidPackage)?;
    for script in ["dev:vite", "dev", "watch", "hot", "dev:assets", "start"] {
        let Some(body) = scripts.get(script) else {
            continue;
        };
        let body = body.as_str().ok_or(InvalidPackage)?;
        let Some(name) = frontend(body) else { continue };
        let manager = manager(root, &pkg)?;
        if !dependencies_present(root, manager) {
            return Err(MissingDependencies);
        }
        result.add(
            name,
            ToolCommand::Script {
                manager,
                script,
                vite: takes_a_config(body),
            },
        );
        break;
    }
    Ok(())
}
