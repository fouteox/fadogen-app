use crate::domain::projects::generation::process::{CommandRunner, GenerationTooling};
use crate::shared::event_emitter::EventEmitter;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

pub async fn run_migrations(
    runner: &impl CommandRunner,
    tooling: &GenerationTooling,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let cmd = tooling.artisan_command(project_path, &["migrate", "--force", "--no-interaction"]);
    runner.run(cmd, "migrations", Some(emitter)).await?;
    Ok(())
}
