use crate::domain::projects::generation::model::CreateLaravelProjectRequest;
use crate::domain::projects::generation::process::{
    artisan_command, composer_command, run_command,
};
use crate::shared::event_emitter::EventEmitter;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

/// All known JS package manager lockfiles.
const ALL_LOCKFILES: &[&str] = &[
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
];

pub async fn post_install(
    request: &CreateLaravelProjectRequest,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    // Run post-root-package-install
    let cmd = composer_command(
        &request.php_version,
        project_path,
        &["run", "post-root-package-install"],
    )?;
    run_command(cmd, "post-root-package-install", Some(emitter)).await?;

    // Generate application key
    let cmd = artisan_command(
        &request.php_version,
        project_path,
        &["key:generate", "--ansi"],
    )?;
    run_command(cmd, "key:generate", Some(emitter)).await?;

    // Remove all JS lockfiles (the chosen package manager will create its own)
    for lockfile in ALL_LOCKFILES {
        let path = project_path.join(lockfile);
        if path.exists() {
            let _ = tokio::fs::remove_file(&path).await;
        }
    }

    // Remove any existing packageManager field (starter kits may set one)
    remove_package_manager_field(project_path).await?;

    // For vp-managed package managers, create an empty lockfile so vp detects
    // the right PM and auto-sets packageManager with the latest version.
    if let Some(lockfile) = request.js_package_manager.lockfile_name() {
        log::info!("[Generation] Creating empty {} for vp detection", lockfile);
        tokio::fs::write(project_path.join(lockfile), "").await?;
    }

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
