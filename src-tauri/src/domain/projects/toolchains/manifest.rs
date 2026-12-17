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
    let manifest = read(root).await?;
    let package = manifest.get("package");
    let floor = package.and_then(|p| p.get("rust-version"));
    if floor
        .and_then(|v| v.get("workspace"))
        .and_then(toml::Value::as_bool)
        != Some(true)
    {
        return Ok(floor.and_then(toml::Value::as_str).map(str::to_owned));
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
    let floor = workspace
        .get("workspace")
        .and_then(|w| w.get("package"))
        .and_then(|p| p.get("rust-version"))
        .and_then(toml::Value::as_str)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Missing workspace.package.rust-version",
            )
        })?;
    Ok(Some(floor.to_owned()))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
