//! The JavaScript side of broadcasting: the packages the front end of a
//! Laravel project imports once `install:broadcasting` has run.
use crate::domain::projects::error::{ProjectError, Result};
use std::path::Path;

fn invalid(detail: impl ToString) -> ProjectError {
    ProjectError::InvalidInput(detail.to_string())
}

/// Declares in `package.json` the packages the broadcasting installer's code
/// imports, the installer adding none with `--without-node`. Returns whether
/// the project has a `package.json` at all.
pub(crate) fn declare_packages(root: &Path) -> Result<bool> {
    let path = root.join("package.json");
    if !path.is_file() {
        return Ok(false);
    }
    let content = std::fs::read_to_string(&path)?;
    let updated = manifest(&content)?;
    if updated != content {
        std::fs::write(path, updated)?;
    }
    Ok(true)
}

fn manifest(content: &str) -> Result<String> {
    let mut manifest: serde_json::Value = serde_json::from_str(content).map_err(invalid)?;
    let has = |package: &str| {
        ["dependencies", "devDependencies"]
            .iter()
            .any(|key| manifest[*key].get(package).is_some())
    };
    let mut packages = vec![("laravel-echo", "^2.6.3"), ("pusher-js", "^8.6.0")];
    if has("vue") {
        packages.push(("@laravel/echo-vue", "^2.6.3"));
    } else if has("react") {
        packages.push(("@laravel/echo-react", "^2.6.3"));
    }
    packages.retain(|(name, _)| !has(name));
    if packages.is_empty() {
        return Ok(content.into());
    }
    let dev = manifest
        .as_object_mut()
        .ok_or_else(|| invalid("Invalid package.json"))?
        .entry("devDependencies")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| invalid("Invalid devDependencies"))?;
    for (name, version) in packages {
        dev.insert(name.into(), version.into());
    }
    serde_json::to_string_pretty(&manifest)
        .map(|s| s + "\n")
        .map_err(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn echo_handles_react_vue_plain_javascript_and_existing_constraints() {
        for (framework, adapter) in [
            ("react", "@laravel/echo-react"),
            ("vue", "@laravel/echo-vue"),
            ("svelte", ""),
        ] {
            let package = json!({"dependencies":{(framework):"*","pusher-js":"^8.1.0"},"scripts":{"build":"vite build"}});
            let installed = manifest(&package.to_string()).unwrap();
            let result = serde_json::from_str::<Value>(&installed).unwrap();
            assert_eq!(result["dependencies"], package["dependencies"]);
            assert_eq!(result["scripts"], package["scripts"]);
            assert!(result["devDependencies"]["laravel-echo"].is_string());
            assert!(result["devDependencies"]["pusher-js"].is_null());
            for name in ["@laravel/echo-react", "@laravel/echo-vue"] {
                assert_eq!(result["devDependencies"][name].is_string(), adapter == name);
            }
            assert_eq!(manifest(&installed).unwrap(), installed);
        }
        assert!(manifest("[]").is_err());
    }
}
