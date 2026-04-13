use crate::domain::projects::error::ProjectError;
use crate::domain::projects::generation::env_editor::update_env_file;
use crate::domain::projects::generation::model::{CreateLaravelProjectRequest, QueueService};
use crate::domain::projects::generation::process::{
    artisan_command, composer_command, js_command, run_command,
};
use crate::shared::event_emitter::EventEmitter;
use std::path::Path;
use uuid::Uuid;

type Result<T> = crate::domain::projects::error::Result<T>;

/// Updates the project .env file, wrapping IO errors into GenerationFailed.
async fn update_project_env(
    project_path: &Path,
    values: &[(&str, &str)],
    step: &str,
) -> Result<()> {
    update_env_file(&project_path.join(".env"), values)
        .await
        .map_err(|e| ProjectError::GenerationFailed {
            step: step.into(),
            detail: e.to_string(),
        })
}

pub async fn install_packages(
    request: &CreateLaravelProjectRequest,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    if request.queue_service == QueueService::Horizon {
        install_horizon(&request.php_version, project_path, emitter).await?;
    }

    if request.reverb {
        install_reverb(request, project_path, emitter).await?;
    }

    if request.octane {
        install_octane(&request.php_version, project_path, emitter).await?;
    }

    if request.scout {
        install_scout(request, project_path, emitter).await?;
    }

    if request.s3_storage {
        install_s3_storage(&request.php_version, project_path, emitter).await?;
    }

    Ok(())
}

async fn install_horizon(
    php_version: &str,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let cmd = composer_command(
        php_version,
        project_path,
        &["require", "laravel/horizon", "--no-interaction"],
    )?;
    run_command(cmd, "packages:horizon", Some(emitter)).await?;

    let cmd = artisan_command(
        php_version,
        project_path,
        &["horizon:install", "--no-interaction"],
    )?;
    run_command(cmd, "packages:horizon-install", Some(emitter)).await?;
    Ok(())
}

async fn install_reverb(
    request: &CreateLaravelProjectRequest,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let cmd = artisan_command(
        &request.php_version,
        project_path,
        &[
            "install:broadcasting",
            "--reverb",
            "--without-node",
            "--no-interaction",
        ],
    )?;
    run_command(cmd, "packages:reverb", Some(emitter)).await?;

    // Configure .env
    let app_id = Uuid::new_v4().to_string();
    let app_key = Uuid::new_v4().to_string();
    let app_secret = Uuid::new_v4().to_string();

    let env_values: Vec<(&str, &str)> = vec![
        ("REVERB_APP_ID", &app_id),
        ("REVERB_APP_KEY", &app_key),
        ("REVERB_APP_SECRET", &app_secret),
        ("REVERB_HOST", "reverb.localhost"),
        ("REVERB_PORT", "443"),
        ("REVERB_SCHEME", "https"),
    ];

    update_project_env(project_path, &env_values, "packages:reverb-env").await?;

    // Install JS echo packages if starter kit present
    if request.has_starter_kit() {
        let cmd = js_command(
            request.js_package_manager,
            project_path,
            &["add", "laravel-echo", "pusher-js"],
        )?;
        run_command(cmd, "packages:reverb-js", Some(emitter)).await?;
    }

    Ok(())
}

async fn install_octane(
    php_version: &str,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let cmd = composer_command(
        php_version,
        project_path,
        &["require", "laravel/octane", "--no-interaction"],
    )?;
    run_command(cmd, "packages:octane", Some(emitter)).await?;

    let cmd = artisan_command(
        php_version,
        project_path,
        &["octane:install", "--server=frankenphp", "--no-interaction"],
    )?;
    run_command(cmd, "packages:octane-install", Some(emitter)).await?;
    Ok(())
}

async fn install_scout(
    request: &CreateLaravelProjectRequest,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let php = &request.php_version;

    let cmd = composer_command(
        php,
        project_path,
        &["require", "laravel/scout", "--no-interaction"],
    )?;
    run_command(cmd, "packages:scout", Some(emitter)).await?;

    let cmd = artisan_command(
        php,
        project_path,
        &[
            "vendor:publish",
            "--provider=Laravel\\Scout\\ScoutServiceProvider",
        ],
    )?;
    run_command(cmd, "packages:scout-publish", Some(emitter)).await?;

    let queue_str = if request.queue_service != QueueService::None {
        "true"
    } else {
        "false"
    };
    let env_values: Vec<(&str, &str)> = vec![
        ("SCOUT_DRIVER", "typesense"),
        ("SCOUT_QUEUE", queue_str),
        ("TYPESENSE_API_KEY", ""),
        ("TYPESENSE_HOST", "127.0.0.1"),
        ("TYPESENSE_PORT", "8108"),
        ("TYPESENSE_PROTOCOL", "http"),
    ];

    update_project_env(project_path, &env_values, "packages:scout-env").await?;

    Ok(())
}

async fn install_s3_storage(
    php_version: &str,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let cmd = composer_command(
        php_version,
        project_path,
        &[
            "require",
            "league/flysystem-aws-s3-v3",
            "^3.0",
            "--with-all-dependencies",
            "--no-interaction",
        ],
    )?;
    run_command(cmd, "packages:s3", Some(emitter)).await?;

    let env_values: Vec<(&str, &str)> = vec![
        ("AWS_ACCESS_KEY_ID", ""),
        ("AWS_SECRET_ACCESS_KEY", ""),
        ("AWS_DEFAULT_REGION", "us-east-1"),
        ("AWS_BUCKET", ""),
    ];

    update_project_env(project_path, &env_values, "packages:s3-env").await?;

    Ok(())
}
