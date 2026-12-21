use std::{io, path::Path};

async fn read(root: &Path) -> io::Result<toml::Table> {
    tokio::fs::read_to_string(root.join("Cargo.toml"))
        .await?
        .parse()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

// Cargo itself can be too old to parse this package's edition. Follow its
// workspace discovery rules without invoking it during the compiler check.
pub async fn minimum(root: &Path) -> io::Result<Option<String>> {
    package_key(root, "rust-version").await
}

pub async fn edition(root: &Path) -> io::Result<Option<String>> {
    package_key(root, "edition").await
}

async fn package_key(root: &Path, key: &str) -> io::Result<Option<String>> {
    let manifest = read(root).await?;
    let package = manifest.get("package");
    let value = package.and_then(|p| p.get(key));
    if value
        .and_then(|v| v.get("workspace"))
        .and_then(toml::Value::as_bool)
        != Some(true)
    {
        return Ok(value.and_then(toml::Value::as_str).map(str::to_owned));
    }
    let workspace = if let Some(path) = package
        .and_then(|p| p.get("workspace"))
        .and_then(toml::Value::as_str)
    {
        read(&root.join(path)).await?
    } else {
        let mut current = manifest;
        for parent in root.ancestors().skip(1) {
            if current.contains_key("workspace") {
                break;
            }
            match read(parent).await {
                Ok(table) => current = table,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            }
        }
        current
    };
    let value = workspace
        .get("workspace")
        .and_then(|w| w.get("package"))
        .and_then(|p| p.get(key))
        .and_then(toml::Value::as_str)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Missing workspace.package.{key}"),
            )
        })?;
    Ok(Some(value.to_owned()))
}

/// What the toolchain file of a project asks of a Rust that rustup does not
/// manage.
#[derive(Debug, PartialEq, Eq)]
pub enum Selection {
    Any,
    /// This release or a later one.
    Release(String),
    /// A channel, a target or a path that only rustup provides.
    Rustup,
}

impl Selection {
    fn channel(channel: &str) -> Self {
        if channel == "stable" {
            Self::Any
        } else if channel.split('.').all(|part| part.parse::<u64>().is_ok()) {
            Self::Release(channel.to_owned())
        } else {
            Self::Rustup
        }
    }
}

/// Reads the toolchain file that applies to the project, the nearest one from
/// its root up, `rust-toolchain` before `rust-toolchain.toml` in a folder, as
/// rustup does.
pub async fn selection(root: &Path) -> io::Result<Selection> {
    for folder in root.ancestors() {
        for name in ["rust-toolchain", "rust-toolchain.toml"] {
            let text = match tokio::fs::read_to_string(folder.join(name)).await {
                Ok(text) => text,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            // The older form is the name of the channel alone.
            if name == "rust-toolchain" && text.trim().lines().count() == 1 {
                return Ok(Selection::channel(text.trim()));
            }
            let file: toml::Table = text
                .parse()
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            let key = |name: &str| file.get("toolchain").and_then(|t| t.get(name));
            let targets = key("targets").and_then(toml::Value::as_array);
            if key("path").is_some() || targets.is_some_and(|targets| !targets.is_empty()) {
                return Ok(Selection::Rustup);
            }
            let channel = key("channel").and_then(toml::Value::as_str);
            return Ok(channel.map_or(Selection::Any, Selection::channel));
        }
    }
    Ok(Selection::Any)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn follows_the_nearest_toolchain_file() {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("crates/app");
        fs::create_dir_all(&app).unwrap();
        let shared = temp.path().join("rust-toolchain.toml");
        fs::write(shared, "[toolchain]\nchannel='1.99'").unwrap();
        let release = |release: &str| Selection::Release(release.into());
        assert_eq!(selection(&app).await.unwrap(), release("1.99"));
        let own = "[toolchain]\nchannel='nightly'";
        fs::write(app.join("rust-toolchain.toml"), own).unwrap();
        assert_eq!(selection(&app).await.unwrap(), Selection::Rustup);
        fs::write(app.join("rust-toolchain"), "1.100.1\n").unwrap();
        assert_eq!(selection(&app).await.unwrap(), release("1.100.1"));
    }

    #[tokio::test]
    async fn resolves_the_floor_before_cargo_can_parse_the_edition() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let app = root.join("crates/app");
        fs::create_dir_all(&app).unwrap();
        let workspace = "[workspace.package]\nrust-version='1.85'";
        let package = "[package]\nedition='2024'\nrust-version.workspace=true";
        fs::write(root.join("Cargo.toml"), workspace).unwrap();
        fs::write(app.join("Cargo.toml"), package).unwrap();
        assert_eq!(minimum(&app).await.unwrap().as_deref(), Some("1.85"));
        fs::write(root.join("Cargo.toml"), format!("{package}\n{workspace}")).unwrap();
        assert_eq!(minimum(root).await.unwrap().as_deref(), Some("1.85"));
        let sibling = root.join("crates/workspace");
        fs::create_dir(&sibling).unwrap();
        fs::write(
            sibling.join("Cargo.toml"),
            "[workspace.package]\nrust-version='1.90'",
        )
        .unwrap();
        fs::write(
            app.join("Cargo.toml"),
            format!("{package}\nworkspace='../workspace'"),
        )
        .unwrap();
        assert_eq!(minimum(&app).await.unwrap().as_deref(), Some("1.90"));
    }
}
