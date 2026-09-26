use crate::domain::projects::generation::model::{CreateLaravelProjectRequest, JsPackageManager};
use crate::domain::projects::generation::process::{CommandRunner, GenerationTooling};
use crate::infra::http::fetch_json;
use crate::shared::event_emitter::EventEmitter;
use serde::Deserialize;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

const BUN_LATEST_RELEASE_URL: &str = "https://api.github.com/repos/oven-sh/bun/releases/latest";

#[derive(Deserialize)]
struct BunRelease {
    tag_name: String,
}

/// All known JS package manager lockfiles.
const ALL_LOCKFILES: &[&str] = &[
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
];

pub async fn post_install(
    runner: &impl CommandRunner,
    tooling: &GenerationTooling,
    request: &CreateLaravelProjectRequest,
    project_path: &Path,
    bun_version: Option<&str>,
    emitter: &EventEmitter,
) -> Result<()> {
    // Run post-root-package-install
    let cmd = tooling.composer_command(project_path, &["run", "post-root-package-install"]);
    runner
        .run(cmd, "post-root-package-install", Some(emitter))
        .await?;

    // Generate application key
    let cmd = tooling.artisan_command(project_path, &["key:generate", "--ansi"]);
    runner.run(cmd, "key:generate", Some(emitter)).await?;

    // Remove all JS lockfiles (the chosen package manager will create its own)
    for lockfile in ALL_LOCKFILES {
        let path = project_path.join(lockfile);
        if path.exists() {
            let _ = tokio::fs::remove_file(&path).await;
        }
    }

    // Remove any existing packageManager field (starter kits may set one)
    remove_package_manager_field(project_path).await?;

    // Tell vp which package manager to use: without a lockfile or a
    // `packageManager` field it falls back to pnpm. npm/pnpm/yarn accept an
    // empty lockfile, which vp detects them from. Bun rejects empty lockfiles,
    // so we set `packageManager` directly to `bun@<latest>`.
    match request.js_package_manager.lockfile_name() {
        Some(lockfile) => {
            log::info!("[Generation] Creating empty {} for vp detection", lockfile);
            tokio::fs::write(project_path.join(lockfile), "").await?;
        }
        None if matches!(request.js_package_manager, JsPackageManager::Bun) => {
            // Resolved ahead of the pipeline whenever the request selects
            // Bun, so the generation itself never reaches the network.
            let version = bun_version.ok_or_else(|| {
                crate::domain::projects::error::ProjectError::GenerationFailed {
                    step: "post-install".into(),
                    detail: "The Bun version to pin was not resolved".into(),
                }
            })?;
            log::info!("[Generation] Pinning packageManager to bun@{}", version);
            set_package_manager_field(project_path, &format!("bun@{version}")).await?;
        }
        None => {}
    }

    Ok(())
}

/// The latest released Bun version, from the GitHub API.
pub async fn fetch_latest_bun_version() -> Result<String> {
    let release: BunRelease = fetch_json(BUN_LATEST_RELEASE_URL, 30).await.map_err(|e| {
        crate::domain::projects::error::ProjectError::GenerationFailed {
            step: "post-install".into(),
            detail: format!("Failed to fetch latest Bun version: {e}"),
        }
    })?;
    Ok(release
        .tag_name
        .strip_prefix("bun-v")
        .unwrap_or(&release.tag_name)
        .to_string())
}

async fn set_package_manager_field(project_path: &Path, value: &str) -> Result<()> {
    let pkg_path = project_path.join("package.json");
    let content = tokio::fs::read_to_string(&pkg_path).await?;
    let mut pkg: serde_json::Value = serde_json::from_str(&content).map_err(|e| {
        crate::domain::projects::error::ProjectError::GenerationFailed {
            step: "post-install".into(),
            detail: format!("Failed to parse package.json: {}", e),
        }
    })?;

    let obj = pkg.as_object_mut().ok_or_else(|| {
        crate::domain::projects::error::ProjectError::GenerationFailed {
            step: "post-install".into(),
            detail: "package.json is not a JSON object".into(),
        }
    })?;
    obj.insert(
        "packageManager".into(),
        serde_json::Value::String(value.into()),
    );

    let output = serde_json::to_string_pretty(&pkg).map_err(|e| {
        crate::domain::projects::error::ProjectError::GenerationFailed {
            step: "post-install".into(),
            detail: format!("Failed to serialize package.json: {}", e),
        }
    })?;
    tokio::fs::write(&pkg_path, output + "\n").await?;
    Ok(())
}

/// Removes the `packageManager` field from package.json if present.
async fn remove_package_manager_field(project_path: &Path) -> Result<()> {
    let pkg_path = project_path.join("package.json");
    if !pkg_path.exists() {
        return Ok(());
    }

    let content = tokio::fs::read_to_string(&pkg_path).await?;
    let mut pkg: serde_json::Value = serde_json::from_str(&content).map_err(|e| {
        crate::domain::projects::error::ProjectError::GenerationFailed {
            step: "post-install".into(),
            detail: format!("Failed to parse package.json: {}", e),
        }
    })?;

    if let Some(obj) = pkg.as_object_mut()
        && obj.remove("packageManager").is_none()
    {
        return Ok(());
    }

    let output = serde_json::to_string_pretty(&pkg).map_err(|e| {
        crate::domain::projects::error::ProjectError::GenerationFailed {
            step: "post-install".into(),
            detail: format!("Failed to serialize package.json: {}", e),
        }
    })?;
    tokio::fs::write(&pkg_path, output + "\n").await?;

    Ok(())
}
