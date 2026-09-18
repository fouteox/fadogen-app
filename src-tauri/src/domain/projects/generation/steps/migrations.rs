use crate::domain::projects::generation::process::{CommandRunner, artisan_command};
use crate::shared::event_emitter::EventEmitter;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

pub async fn run_migrations(
    runner: &impl CommandRunner,
    php_version: &str,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let cmd = artisan_command(
        php_version,
        project_path,
        &["migrate", "--force", "--no-interaction"],
    )?;
    runner.run(cmd, "migrations", Some(emitter)).await?;
    Ok(())
}
