//! The commands a starter kit asks the Laravel installer to run once its
//! project is created, under `extra.laravel.installer.post-create-project` of
//! its `composer.json`. An official kit finishes itself there: it keeps the
//! chosen features and removes its own tooling, that very hook included,
//! which Composer would otherwise run again at every update.
use crate::domain::projects::error::ProjectError;
use crate::domain::projects::generation::process::{CommandRunner, GenerationTooling};
use crate::shared::event_emitter::EventEmitter;
use std::ffi::OsStr;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

pub async fn run(
    runner: &impl CommandRunner,
    tooling: &GenerationTooling,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let manifest = match tokio::fs::read(project_path.join("composer.json")).await {
        Ok(manifest) => manifest,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for hook in declared(&manifest)? {
        // Composer's notation: `@php` is the PHP that runs Composer. The
        // answers of a hook are its defaults, no one being there to give any.
        let Some(command) = hook.strip_prefix("@php ") else {
            log::warn!("[Generation] Starter kit hook left to the user: {hook}");
            continue;
        };
        let args: Vec<&OsStr> = command
            .split_whitespace()
            .chain(["--no-interaction"])
            .map(OsStr::new)
            .collect();
        let cmd = tooling.php_command(project_path, &args);
        runner.run(cmd, "kit-hook", Some(emitter)).await?;
    }
    Ok(())
}

fn declared(manifest: &[u8]) -> Result<Vec<String>> {
    let manifest: serde_json::Value =
        serde_json::from_slice(manifest).map_err(|e| ProjectError::GenerationFailed {
            step: "kit-hook".into(),
            detail: format!("Failed to parse composer.json: {e}"),
        })?;
    let hooks = &manifest["extra"]["laravel"]["installer"]["post-create-project"];
    Ok(hooks
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|hook| hook.as_str().map(str::to_owned))
        .collect())
}
