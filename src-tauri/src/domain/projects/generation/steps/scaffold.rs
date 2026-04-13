use crate::domain::projects::generation::model::CreateLaravelProjectRequest;
use crate::domain::projects::generation::process::{composer_command, run_command};
use crate::shared::event_emitter::EventEmitter;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

/// Builds the scaffold args for composer create-project.
pub fn build_scaffold_args<'a>(package: &'a str, project_name: &'a str, dev: bool) -> Vec<&'a str> {
    let mut args = vec![
        "create-project",
        package,
        project_name,
        "--no-interaction",
        "--remove-vcs",
        "--prefer-dist",
        "--no-scripts",
    ];
    if dev {
        args.push("--stability=dev");
    }
    args
}

pub async fn scaffold(
    request: &CreateLaravelProjectRequest,
    parent_dir: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let (package, dev) = request.resolve_composer_package();
    let args = build_scaffold_args(package, &request.project_name, dev);
    let cmd = composer_command(&request.php_version, parent_dir, &args)?;
    run_command(cmd, "scaffold", Some(emitter)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_scaffold_args_no_starter_kit() {
        let args = build_scaffold_args("laravel/laravel:^12", "myapp", false);
        assert!(args.contains(&"laravel/laravel:^12"));
        assert!(!args.contains(&"--stability=dev"));
    }

    #[test]
    fn test_build_scaffold_args_dev() {
        let args = build_scaffold_args("laravel/react-starter-kit", "myapp", true);
        assert!(args.contains(&"laravel/react-starter-kit"));
        assert!(args.contains(&"--stability=dev"));
    }

    #[test]
    fn test_build_scaffold_args_custom_repo() {
        let args = build_scaffold_args("vendor/custom-kit", "myapp", true);
        assert!(args.contains(&"vendor/custom-kit"));
        assert!(args.contains(&"--stability=dev"));
    }
}
