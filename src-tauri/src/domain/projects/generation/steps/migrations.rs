use crate::domain::projects::generation::process::{artisan_command, run_command};
use crate::shared::event_emitter::EventEmitter;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

pub async fn run_migrations(
    php_version: &str,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let cmd = artisan_command(
        php_version,
        project_path,
        &["migrate", "--force", "--no-interaction"],
    )?;
    run_command(cmd, "migrations", Some(emitter)).await?;
    Ok(())
}
