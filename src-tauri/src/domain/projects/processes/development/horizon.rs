//! Inspect only literal supervisor arrays. A dynamic PHP configuration is
//! never evaluated during discovery and cannot prove that Horizon has work.
use super::{Path, text};

pub(super) fn covers(root: &Path, environment: &str) -> bool {
    for file in [
        "config/horizon.php",
        "vendor/laravel/horizon/config/horizon.php",
    ] {
        match text(&root.join(file)) {
            Ok(Some(config)) => return configured(&config, environment),
            Ok(None) => continue,
            Err(_) => return false,
        }
    }
    // Horizon's published defaults cover production and local.
    environment == "local"
}

fn configured(config: &str, environment: &str) -> bool {
    let code: String = config
        .lines()
        .map(|line| line.split("//").next().unwrap_or("").trim())
        .filter(|line| !line.starts_with(['#', '/', '*']))
        .flat_map(str::chars)
        .filter(|c| !c.is_whitespace())
        .map(|c| if c == '"' { '\'' } else { c })
        .collect();
    let Some((_, tail)) = code.split_once("'environments'=>[") else {
        return false;
    };
    let mut wildcard = false;
    let mut rest = tail;
    while let Some(entry) = rest.strip_prefix('\'') {
        let Some((name, body)) = entry.split_once("'=>[") else {
            return false;
        };
        let mut depth = 1;
        let Some(end) = body.find(|c| {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
            depth == 0
        }) else {
            return false;
        };
        let supervisors = &body[..end];
        let configured = supervisors.starts_with('\'') && supervisors.contains("'=>[");
        if name == environment {
            return configured;
        }
        if name == "*" {
            wildcard = configured;
        }
        rest = body[end + 1..].trim_start_matches(',');
    }
    wildcard
}
