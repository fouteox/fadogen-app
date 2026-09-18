use crate::domain::projects::generation::model::CreateLaravelProjectRequest;
use crate::domain::projects::generation::process::{CommandRunner, GenerationTooling};
use crate::shared::event_emitter::EventEmitter;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

pub async fn install_js_deps(
    runner: &impl CommandRunner,
    tooling: &GenerationTooling,
    request: &CreateLaravelProjectRequest,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    if !project_path.join("package.json").exists() {
        return Ok(());
    }

    log::info!(
        "[Generation] Installing JS deps with {:?} in {}",
        request.js_package_manager,
        project_path.display()
    );
    let cmd = tooling.js_command(request.js_package_manager, project_path, &["install"]);
    runner.run(cmd, "js-deps", Some(emitter)).await?;
    Ok(())
}
