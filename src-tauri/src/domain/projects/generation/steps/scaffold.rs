use crate::domain::projects::generation::model::{
    CreateLaravelProjectRequest, CreateSymfonyProjectRequest,
};
use crate::domain::projects::generation::process::{CommandRunner, composer_command};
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
    runner: &impl CommandRunner,
    request: &CreateLaravelProjectRequest,
    parent_dir: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let (package, dev) = request.resolve_composer_package();
    let args = build_scaffold_args(package, &request.project_name, dev);
    let cmd = composer_command(&request.php_version, parent_dir, &args)?;
    runner.run(cmd, "scaffold", Some(emitter)).await?;
    Ok(())
}

/// Builds the scaffold args for the Symfony skeleton.
///
/// Unlike the Laravel scaffold, `--no-scripts` must NOT be passed: Flex
/// applies its recipes (the `.env`, `config/`, `symfony.lock`) from
/// Composer's script events (`POST_CREATE_PROJECT_CMD`, `POST_UPDATE_CMD`),
/// which `--no-scripts` suppresses, the project would come out without any
/// configuration.
pub fn build_symfony_scaffold_args(project_name: &str) -> Vec<&str> {
    vec![
        "create-project",
        "symfony/skeleton",
        project_name,
        "--no-interaction",
        "--remove-vcs",
        "--prefer-dist",
    ]
}

pub async fn scaffold_symfony(
    runner: &impl CommandRunner,
    request: &CreateSymfonyProjectRequest,
    parent_dir: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let args = build_symfony_scaffold_args(&request.project_name);
    let cmd = composer_command(&request.php_version, parent_dir, &args)?;
    runner.run(cmd, "scaffold", Some(emitter)).await?;

    // Per the Symfony setup docs, a traditional web application is the bare
    // skeleton plus the `webapp` pack, installed as a second Composer gesture
    // inside the project (scripts on, so the pack's recipes apply too).
    if request.project_type.installs_webapp_pack() {
        let project_path = parent_dir.join(&request.project_name);
        let cmd = composer_command(
            &request.php_version,
            &project_path,
            &["require", "webapp", "--no-interaction"],
        )?;
        runner.run(cmd, "scaffold:webapp", Some(emitter)).await?;
    }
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

    #[test]
    fn test_build_symfony_scaffold_args_uses_bare_skeleton() {
        let args = build_symfony_scaffold_args("myapp");
        assert_eq!(args[..3], ["create-project", "symfony/skeleton", "myapp"]);
        assert!(args.contains(&"--no-interaction"));
    }

    #[test]
    fn test_build_symfony_scaffold_args_keeps_scripts_enabled() {
        // Flex applies its recipes from Composer script events: passing
        // --no-scripts would scaffold a project without .env or config/.
        let args = build_symfony_scaffold_args("myapp");
        assert!(!args.contains(&"--no-scripts"));
    }
}
