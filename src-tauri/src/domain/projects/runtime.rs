//! Identify the application from its direct dependencies. Discovery must
//! never invoke a compiler or execute anything from a watched directory.

use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ProjectRuntime {
    /// The existing PHP and static site path.
    #[default]
    Php,
    LaravelRust,
    LaravelGo,
    Ambiguous,
}

impl ProjectRuntime {
    pub fn is_php(self) -> bool {
        self == Self::Php
    }

    pub fn detect(root: &Path) -> Self {
        let rust = manifest(root, "Cargo.toml").is_some_and(|text| requires_rust(&text));
        let go = manifest(root, "go.mod").is_some_and(|text| requires_go(&text));
        if !rust && !go {
            return Self::Php;
        }
        // A PHP application can carry an auxiliary Go or Rust tool.
        if manifest(root, "composer.json")
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .is_some_and(|json| {
                [
                    "laravel/framework",
                    "symfony/framework-bundle",
                    "symfony/runtime",
                ]
                .iter()
                .any(|key| json["require"].get(*key).is_some())
            })
        {
            return Self::Php;
        }
        match (rust, go) {
            (true, true) => Self::Ambiguous,
            (true, false) => Self::LaravelRust,
            _ => Self::LaravelGo,
        }
    }
}

fn manifest(root: &Path, name: &str) -> Option<String> {
    const LIMIT: u64 = 1024 * 1024;
    let path = root.join(name);
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= LIMIT as usize).then_some(text)
}

fn requires_rust(text: &str) -> bool {
    let Ok(manifest) = toml::from_str::<toml::Table>(text) else {
        return false;
    };
    manifest
        .get("dependencies")
        .and_then(toml::Value::as_table)
        .is_some_and(|deps| {
            deps.iter().any(|(name, spec)| {
                (spec.is_str() || spec.is_table())
                    && spec
                        .get("package")
                        .and_then(toml::Value::as_str)
                        .unwrap_or(name)
                        == "laravel-rust"
            })
        })
}

fn requires_go(text: &str) -> bool {
    let mut block = false;
    for line in text.lines() {
        let (directive, comment) = line.split_once("//").unwrap_or((line, ""));
        let mut words = directive.split_whitespace();
        if !block && words.next() != Some("require") {
            continue;
        }
        match words.next() {
            Some("(") => block = true,
            Some(")") => block = false,
            Some("go.laravel.com" | "\"go.laravel.com\"" | "`go.laravel.com`")
                if words.next().is_some_and(|version| version.starts_with('v'))
                    && words.next().is_none()
                    && comment.split_whitespace().next() != Some("indirect") =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::write;

    #[test]
    fn only_direct_framework_dependencies_select_a_compiler() {
        assert!(requires_go("module app\nrequire go.laravel.com v0.4.0"));
        assert!(requires_go(
            "require (\r\n\tgo.laravel.com v0.4.0 // pinned\r\n)"
        ));
        for text in [
            "module go.laravel.com",
            "replace go.laravel.com => ../local",
            "// require go.laravel.com v0.4.0",
            "require go.laravel.com/x v1.0.0",
            "require go.laravel.com v0.4.0 // indirect",
        ] {
            assert!(!requires_go(text));
        }
        assert!(requires_rust(
            "[dependencies]\nlaravel-rust = { version = '0.4' }"
        ));
        assert!(requires_rust(
            "[dependencies.web]\npackage = 'laravel-rust'\nversion = '0.4'"
        ));
        for text in [
            "[dev-dependencies]\nlaravel-rust='0.4'",
            "[package]\nname='laravel-rust'",
            "[dependencies]\n# laravel-rust='0.4'",
            "[dependencies]\nlaravel-rust-extra='0.4'",
            "[dependencies]\nlaravel-rust={package='other'}",
            "invalid toml",
        ] {
            assert!(!requires_rust(text));
        }
    }

    #[test]
    fn mixed_roots_are_deterministic_and_vite_does_not_hide_laravel() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root.join("package.json"), "{}").unwrap();
        write(root.join("go.mod"), "require go.laravel.com v0.4.0").unwrap();
        assert_eq!(ProjectRuntime::detect(root), ProjectRuntime::LaravelGo);
        write(
            root.join("Cargo.toml"),
            "[dependencies]\nlaravel-rust='0.4'",
        )
        .unwrap();
        assert_eq!(ProjectRuntime::detect(root), ProjectRuntime::Ambiguous);
        write(
            root.join("composer.json"),
            r#"{"require":{"laravel/framework":"^13"}}"#,
        )
        .unwrap();
        assert_eq!(ProjectRuntime::detect(root), ProjectRuntime::Php);
    }
}
