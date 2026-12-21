//! Inspect only literal supervisor arrays. A dynamic PHP configuration is
//! never evaluated during discovery and cannot prove that Horizon has work.
use super::{Path, text};

pub(super) fn covers(root: &Path, environment: &str, queue: &str) -> bool {
    for file in [
        "config/horizon.php",
        "vendor/laravel/horizon/config/horizon.php",
    ] {
        match text(&root.join(file)) {
            Ok(Some(config)) => return configured(&config, environment, queue),
            Ok(None) => continue,
            Err(_) => return false,
        }
    }
    environment == "local" && queue == "default"
}

// Iterate only the named arrays immediately inside a literal PHP array.
fn entries(mut rest: &str) -> impl Iterator<Item = (&str, &str)> {
    std::iter::from_fn(move || {
        let (name, body) = rest.strip_prefix('\'')?.split_once("'=>[")?;
        if name.contains('\'') {
            return None;
        }
        let mut depth = 1;
        let end = body.find(|c| {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
            depth == 0
        })?;
        rest = body[end + 1..].trim_start_matches(',');
        Some((name, &body[..end]))
    })
}

fn configured(config: &str, environment: &str, queue: &str) -> bool {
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
    let Some((_, supervisors)) = entries(tail)
        .find(|(name, _)| *name == environment)
        .or_else(|| entries(tail).find(|(name, _)| *name == "*"))
    else {
        return false;
    };
    let defaults = code
        .split_once("'defaults'=>[")
        .map_or("", |(_, body)| body);
    entries(supervisors).any(|(name, options)| {
        let base = entries(defaults)
            .find(|(key, _)| *key == name)
            .map_or("", |(_, body)| body);
        let source = |key: &str| if options.contains(key) { options } else { base };
        let connection = source("'connection'=>");
        if connection.contains("'connection'=>") && !connection.contains("'connection'=>'redis'") {
            return false;
        }
        let queues = source("'queue'=>");
        let Some((_, values)) = queues.split_once("'queue'=>") else {
            return queue == "default";
        };
        if let Some(array) = values.strip_prefix('[') {
            array
                .split(']')
                .next()
                .unwrap_or("")
                .split(',')
                .any(|value| {
                    value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) == Some(queue)
                })
        } else {
            values
                .strip_prefix('\'')
                .and_then(|v| v.split_once('\''))
                .is_some_and(|(value, _)| value == queue)
        }
    })
}
