use crate::domain::projects::generation::process::{git_command, run_command};
use crate::shared::event_emitter::EventEmitter;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

pub async fn git_init(project_path: &Path, emitter: &EventEmitter) -> Result<()> {
    run_command(
        git_command(project_path, &["init"]),
        "git:init",
        Some(emitter),
    )
    .await?;
    run_command(
        git_command(project_path, &["add", "."]),
        "git:add",
        Some(emitter),
    )
    .await?;
    run_command(
        git_command(project_path, &["commit", "-m", "Initial commit"]),
        "git:commit",
        Some(emitter),
    )
    .await?;
    Ok(())
}
