use crate::domain::projects::generation::model::{CreateLaravelProjectRequest, TestingFramework};
use crate::domain::projects::generation::process::{CommandRunner, composer_command};
use crate::infra::paths;
use crate::shared::event_emitter::EventEmitter;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

pub async fn configure_testing(
    runner: &impl CommandRunner,
    request: &CreateLaravelProjectRequest,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    if request.testing_framework == TestingFramework::Phpunit {
        return Ok(());
    }

    let php = &request.php_version;

    // Remove phpunit
    let cmd = composer_command(
        php,
        project_path,
        &["remove", "phpunit/phpunit", "--dev", "--no-interaction"],
    )?;
    runner
        .run(cmd, "testing:remove-phpunit", Some(emitter))
        .await?;

    // Install pest
    let cmd = composer_command(
        php,
        project_path,
        &[
            "require",
            "pestphp/pest",
            "pestphp/pest-plugin-laravel",
            "--dev",
            "--no-interaction",
        ],
    )?;
    runner
        .run(cmd, "testing:install-pest", Some(emitter))
        .await?;

    // pest --init
    let pest_bin = project_path.join("vendor").join("bin").join("pest");
    let mut cmd = paths::php_command(php)?;
    cmd.arg(&pest_bin).arg("--init").current_dir(project_path);
    runner.run(cmd, "testing:pest-init", Some(emitter)).await?;

    if request.has_starter_kit() {
        // Install drift for starter kit test migration
        let cmd = composer_command(
            php,
            project_path,
            &[
                "require",
                "pestphp/pest-plugin-drift",
                "--dev",
                "--no-interaction",
            ],
        )?;
        runner
            .run(cmd, "testing:install-drift", Some(emitter))
            .await?;

        // Run drift
        let mut cmd = paths::php_command(php)?;
        cmd.arg(&pest_bin).arg("--drift").current_dir(project_path);
        runner.run(cmd, "testing:drift", Some(emitter)).await?;

        // Remove drift
        let cmd = composer_command(
            php,
            project_path,
            &[
                "remove",
                "pestphp/pest-plugin-drift",
                "--dev",
                "--no-interaction",
            ],
        )?;
        runner
            .run(cmd, "testing:remove-drift", Some(emitter))
            .await?;
    } else {
        // Remove example tests
        for test_file in &[
            "tests/Feature/ExampleTest.php",
            "tests/Unit/ExampleTest.php",
        ] {
            let path = project_path.join(test_file);
            if path.exists()
                && let Err(e) = tokio::fs::remove_file(&path).await
            {
                log::warn!("Failed to remove {test_file}: {e}");
            }
        }
    }

    Ok(())
}
