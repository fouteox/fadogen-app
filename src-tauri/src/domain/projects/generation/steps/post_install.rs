use crate::domain::projects::generation::model::CreateLaravelProjectRequest;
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

    super::js_manifest::prepare(project_path, request.js_package_manager, bun_version).await
}

/// The latest released Bun version, from the GitHub API.
pub async fn fetch_latest_bun_version() -> Result<String> {
    let release: BunRelease = fetch_json(BUN_LATEST_RELEASE_URL, 30).await.map_err(|e| {
        crate::domain::projects::error::ProjectError::GenerationFailed {
            step: "post-install".into(),
            detail: format!("Failed to fetch latest Bun version: {e}"),
        }
    })?;
    Ok(release.tag_name.trim_prefix("bun-v").to_string())
}
