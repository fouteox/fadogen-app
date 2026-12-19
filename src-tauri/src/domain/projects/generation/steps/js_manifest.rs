//! Choose the package manager before vp installs the scaffold's dependencies.
use super::super::model::JsPackageManager;
use crate::domain::projects::error::{ProjectError, Result};
use std::io::ErrorKind;
use std::path::Path;
use tokio::fs;

const LOCKFILES: &[&str] = &[
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
];

fn failed(detail: impl ToString) -> ProjectError {
    ProjectError::GenerationFailed {
        step: "post-install".into(),
        detail: detail.to_string(),
    }
}

pub(super) async fn prepare(
    root: &Path,
    manager: JsPackageManager,
    bun_version: Option<&str>,
) -> Result<()> {
    let path = root.join("package.json");
    match fs::symlink_metadata(&path).await {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
        Ok(meta) if !meta.is_file() => return Err(failed("Expected a regular package.json")),
        Ok(_) => {}
    }
    let bytes = fs::read(&path).await?;
    let mut pkg: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| failed(format!("Failed to parse package.json: {e}")))?;
    let fields = pkg
        .as_object_mut()
        .ok_or_else(|| failed("package.json is not a JSON object"))?;
    let changed = if manager == JsPackageManager::Bun {
        let version =
            bun_version.ok_or_else(|| failed("The Bun version to pin was not resolved"))?;
        fields.insert("packageManager".into(), format!("bun@{version}").into());
        true
    } else if manager == JsPackageManager::Yarn {
        // Use the same modern Yarn for local lockfile creation and Corepack in CI.
        fields.insert("packageManager".into(), "yarn@4.9.4".into());
        true
    } else {
        fields.remove("packageManager").is_some()
    };
    for name in LOCKFILES {
        match fs::remove_file(root.join(name)).await {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    if changed {
        let output = serde_json::to_string_pretty(&pkg).map_err(failed)?;
        fs::write(path, output + "\n").await?;
    }
    // vp accepts an empty lock for npm, pnpm and Yarn. Bun needs packageManager.
    if let Some(name) = manager.lockfile_name() {
        fs::File::create_new(root.join(name)).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn only_the_requested_manager_can_be_detected_after_switching_kits() {
        for (manager, expected) in [
            (JsPackageManager::Npm, Some("package-lock.json")),
            (JsPackageManager::Pnpm, Some("pnpm-lock.yaml")),
            (JsPackageManager::Yarn, Some("yarn.lock")),
            (JsPackageManager::Bun, None),
        ] {
            let kit = tempfile::tempdir().unwrap();
            let root = kit.path();
            prepare(root, manager, None).await.unwrap();
            assert_eq!(root.read_dir().unwrap().count(), 0);
            let path = root.join("package.json");
            fs::write(
                &path,
                r#"{"packageManager":"yarn@1.2.3","scripts":{"build":"vite build"}}"#,
            )
            .unwrap();
            for lock in [
                "package-lock.json",
                "pnpm-lock.yaml",
                "yarn.lock",
                "bun.lock",
                "bun.lockb",
            ] {
                fs::write(root.join(lock), "stale").unwrap();
            }
            prepare(root, manager, Some("1.4.2")).await.unwrap();
            let pkg: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(pkg["scripts"]["build"], "vite build");
            if let Some(name) = expected {
                assert_eq!(root.read_dir().unwrap().count(), 2);
                assert!(fs::read(root.join(name)).unwrap().is_empty());
                if manager == JsPackageManager::Yarn {
                    // Corepack otherwise defaults to Classic, which lacks --immutable.
                    assert_eq!(pkg["packageManager"], "yarn@4.9.4");
                } else {
                    assert!(pkg.get("packageManager").is_none());
                }
            } else {
                assert_eq!(root.read_dir().unwrap().count(), 1);
                assert_eq!(pkg["packageManager"], "bun@1.4.2");
            }
        }
    }

    #[tokio::test]
    async fn invalid_input_does_not_destroy_the_original_lock_or_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("package.json");
        let lock = dir.path().join("yarn.lock");
        fs::write(&lock, "original").unwrap();
        for manifest in ["[", "[]", "null", "{}"] {
            fs::write(&path, manifest).unwrap();
            assert!(
                prepare(dir.path(), JsPackageManager::Bun, None)
                    .await
                    .is_err()
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), manifest);
            assert_eq!(fs::read_to_string(&lock).unwrap(), "original");
        }
    }
}
