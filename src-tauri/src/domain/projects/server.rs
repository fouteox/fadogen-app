use std::io;
use std::path::Path;
use tokio::fs;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    specta::Type,
    sqlx::Type,
)]
#[serde(rename_all = "kebab-case")]
#[sqlx(rename_all = "kebab-case")]
pub enum ProjectServer {
    Php,
    LaravelRust,
    LaravelGo,
    Custom,
}

impl ProjectServer {
    pub fn is_compiled(self) -> bool {
        matches!(self, Self::LaravelRust | Self::LaravelGo)
    }
}

pub async fn detect(root: &Path) -> io::Result<ProjectServer> {
    for entry in ["artisan", "public/index.php"] {
        if regular_file(&root.join(entry)).await? {
            return Ok(ProjectServer::Php);
        }
    }
    if matches_manifest(&root.join("Cargo.toml"), requires_rust).await? {
        return Ok(ProjectServer::LaravelRust);
    }
    if matches_manifest(&root.join("go.mod"), requires_go).await? {
        return Ok(ProjectServer::LaravelGo);
    }
    // A standalone PHP index is weaker evidence than a Laravel manifest.
    if regular_file(&root.join("index.php")).await? {
        return Ok(ProjectServer::Php);
    }
    Ok(ProjectServer::Custom)
}

async fn regular_file(path: &Path) -> io::Result<bool> {
    match fs::metadata(path).await {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

async fn matches_manifest(path: &Path, matches: fn(&str) -> bool) -> io::Result<bool> {
    if !regular_file(path).await? {
        return Ok(false);
    }
    Ok(str::from_utf8(&fs::read(path).await?).is_ok_and(matches))
}

fn requires_rust(manifest: &str) -> bool {
    let Ok(root) = manifest.parse::<toml::Table>() else {
        return false;
    };
    root.get("dependencies")
        .and_then(toml::Value::as_table)
        .is_some_and(|deps| {
            deps.iter().any(|(name, spec)| {
                let package = spec.get("package").and_then(toml::Value::as_str);
                (spec.is_str() || spec.is_table()) && package.unwrap_or(name) == "laravel-rust"
            })
        })
}

fn requires_go(manifest: &str) -> bool {
    let mut in_require = false;
    for line in manifest.lines() {
        let line = line.split_once("//").map_or(line, |(code, _)| code).trim();
        if line == ")" {
            in_require = false;
            continue;
        }
        let mut words = line.split_ascii_whitespace();
        if !in_require && words.next() != Some("require") {
            continue;
        }
        match words.next() {
            Some("(") => in_require = true,
            Some("go.laravel.com" | "\"go.laravel.com\"" | "`go.laravel.com`")
                if words.next().is_some() && words.next().is_none() =>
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

    #[test]
    fn laravel_starters() {
        // laravel/rust blob 4088dafdffbf35750a46e755744ec36511439348
        assert!(requires_rust(include_str!("fixtures/Cargo.toml")));
        // laravel/go blob ad3f4a04914da714fc1da0ecfbdad3b230141628
        assert!(requires_go(include_str!("fixtures/go.mod")));
    }

    #[test]
    fn only_direct_runtime_dependencies_count() {
        assert!(requires_rust(
            "[dependencies.app]\npackage='laravel-rust'\nversion='1'"
        ));
        for manifest in [
            "[dev-dependencies]\nlaravel-rust='1'",
            "[dependencies]\n# laravel-rust='1'",
            "[workspace]\nmembers=['laravel-rust']",
            "[workspace.dependencies]\nlaravel-rust='1'",
            "[dependencies.laravel-rust]\npackage='other'",
        ] {
            assert!(!requires_rust(manifest), "{manifest}");
        }
    }

    #[test]
    fn only_require_directives_count() {
        assert!(requires_go(
            "require (\n\tgo.laravel.com v1.0.0 // indirect\n)"
        ));
        for manifest in [
            "// require go.laravel.com v1.0.0",
            "require go.laravel.com/other v1.0.0",
            "replace go.laravel.com => ../local",
            "exclude (\ngo.laravel.com v1.0.0\n)",
            "require (\n)\nreplace (\ngo.laravel.com v1.0.0 => ../local\n)",
        ] {
            assert!(!requires_go(manifest), "{manifest}");
        }
    }
}

#[cfg(test)]
mod detection_tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn entry_points_and_laravel_manifests_have_stable_precedence() -> std::io::Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        assert_eq!(detect(root).await?, ProjectServer::Custom);
        fs::write(root.join("index.php"), "<?php")?;
        assert_eq!(detect(root).await?, ProjectServer::Php);
        fs::write(root.join("go.mod"), include_bytes!("fixtures/go.mod"))?;
        assert_eq!(detect(root).await?, ProjectServer::LaravelGo);
        fs::write(
            root.join("Cargo.toml"),
            include_bytes!("fixtures/Cargo.toml"),
        )?;
        assert_eq!(detect(root).await?, ProjectServer::LaravelRust);
        fs::write(root.join("artisan"), "")?;
        assert_eq!(detect(root).await?, ProjectServer::Php);
        fs::remove_file(root.join("artisan"))?;
        fs::create_dir(root.join("public"))?;
        fs::write(root.join("public/index.php"), "")?;
        assert_eq!(detect(root).await?, ProjectServer::Php);
        Ok(())
    }
}
