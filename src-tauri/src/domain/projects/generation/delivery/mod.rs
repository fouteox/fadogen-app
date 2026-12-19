//! Production files committed with every new project. No local paths or credentials.
use super::model::{
    CreateLaravelProjectRequest, CreateSymfonyProjectRequest, JsPackageManager, QueueBackend,
    QueueService, SymfonyProjectType,
};
use super::steps::env_config::laravel_database;
use super::steps::git_init;
use crate::domain::projects::error::{ProjectError, Result};
use crate::domain::servers::deployment::workflow;
use crate::domain::units::catalog::frankenphp_image;
use std::{fs, io::Write, path::Path};

#[derive(Clone, Copy)]
enum PhpApp {
    Laravel {
        assets: Option<JsPackageManager>,
        octane: bool,
    },
    Symfony(SymfonyProjectType),
}

fn php(version: &str, app: PhpApp) -> Result<String> {
    // The FrankenPHP line starts at 8.3. Native 8.2 sites can use FPM.
    let image = if version == "8.2" && !matches!(app, PhpApp::Laravel { octane: true, .. }) {
        "docker.io/serversideup/php:8.2.37-fpm-nginx-v5.2.9".to_owned()
    } else {
        frankenphp_image(version)
            .ok_or_else(|| {
                ProjectError::InvalidInput(format!(
                    "No FrankenPHP production image for PHP {version}"
                ))
            })?
            .reference()
    };
    let environment = match app {
        PhpApp::Laravel { .. } => "APP_ENV=production APP_DEBUG=false",
        PhpApp::Symfony(_) => "APP_ENV=prod APP_DEBUG=0",
    };
    let mut recipe = format!(
        "FROM {image} AS base
ENV {environment}
WORKDIR /var/www/html

FROM base AS build
COPY --chown=www-data:www-data . .
"
    );
    if matches!(app, PhpApp::Symfony(_)) {
        // Symfony Runtime otherwise tries to open .env before handling any request.
        recipe.push_str("RUN composer config --json extra.runtime.disable_dotenv true\n");
    } else {
        // Restore the writable directories excluded from the build context.
        recipe.push_str(
            "RUN mkdir -p storage/app/private storage/app/public storage/framework/cache/data\n",
        );
    }
    recipe.push_str("RUN composer install --no-dev --no-interaction --prefer-dist --optimize-autoloader --no-scripts\n");
    match app {
        PhpApp::Laravel {
            assets: Some(manager),
            ..
        } => {
            // Wayfinder invokes Artisan during the Vite build.
            recipe.push_str("COPY --from=node:22.21.1-bookworm-slim /usr/local/ /usr/local/\n");
            let command = match manager {
                JsPackageManager::Npm => "npm ci && npm run build",
                JsPackageManager::Pnpm => {
                    "corepack pnpm install --frozen-lockfile && corepack pnpm run build"
                }
                JsPackageManager::Yarn => {
                    "corepack yarn install --immutable && corepack yarn run build"
                }
                JsPackageManager::Bun => {
                    recipe.push_str(
                        "COPY --from=oven/bun:__BUN_VERSION__ /usr/local/bin/bun /usr/local/bin/bun\n",
                    );
                    "bun install --frozen-lockfile && bun run build"
                }
            };
            recipe.push_str(&format!("RUN {command} && rm -rf node_modules\n"));
        }
        PhpApp::Symfony(SymfonyProjectType::Webapp) => {
            recipe.push_str("RUN php bin/console importmap:install && php bin/console asset-map:compile && rm -rf var/cache/*\n");
        }
        _ => {}
    }
    recipe.push_str("\nFROM base AS runtime\nCOPY --from=build --chown=www-data:www-data /var/www/html/ ./\nEXPOSE 8080\n");
    if matches!(app, PhpApp::Laravel { octane: true, .. }) {
        recipe.push_str("CMD [\"php\", \"artisan\", \"octane:start\", \"--server=frankenphp\", \"--host=0.0.0.0\", \"--port=8080\"]\n");
    }
    Ok(recipe)
}

fn has_asset_build(root: &Path) -> Result<bool> {
    let assets = if root.join("package.json").try_exists()? {
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("package.json"))?)
                .map_err(|e| ProjectError::InvalidInput(e.to_string()))?;
        manifest["scripts"]["build"]
            .as_str()
            .is_some_and(|script| !script.trim().is_empty())
    } else {
        false
    };
    Ok(assets)
}

pub(super) fn laravel(
    root: &Path,
    request: &CreateLaravelProjectRequest,
    bun_version: Option<&str>,
) -> Result<()> {
    let assets = has_asset_build(root)?;
    let (recipe, notes) = render_laravel(request, assets, bun_version)?;
    write(root, &recipe, &notes)
}

fn render_laravel(
    request: &CreateLaravelProjectRequest,
    assets: bool,
    bun_version: Option<&str>,
) -> Result<(String, String)> {
    let mut recipe = php(
        &request.php_version,
        PhpApp::Laravel {
            assets: assets.then_some(request.js_package_manager),
            octane: request.octane,
        },
    )?;
    if assets && request.js_package_manager == JsPackageManager::Bun {
        let version = bun_version
            .filter(|v| {
                v.split('.').count() == 3
                    && v.split('.')
                        .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
            .ok_or_else(|| ProjectError::InvalidInput("Invalid Bun version".into()))?;
        recipe = recipe.replace("__BUN_VERSION__", version);
    }
    let (driver, _) = laravel_database(request.database);
    recipe.push_str(&format!("ENV DB_CONNECTION={driver}\n"));
    let mut notes = String::from(
        "Configure APP_KEY and persistent database storage on the target before deployment. Keep secrets outside the build.\n",
    );
    if request.queue_service == QueueService::None {
        recipe.push_str("ENV QUEUE_CONNECTION=sync\n");
    } else {
        match request.queue_backend {
            QueueBackend::Redis | QueueBackend::Valkey => recipe
                .push_str("ENV QUEUE_CONNECTION=redis CACHE_STORE=redis SESSION_DRIVER=redis\n"),
            QueueBackend::Database => recipe.push_str("ENV QUEUE_CONNECTION=database\n"),
        }
        let worker = match request.queue_service {
            QueueService::Horizon => "horizon",
            _ => "queue:work",
        };
        notes.push_str(&format!(
            "Run `php artisan {worker}` as a separate worker.\n"
        ));
    }
    if request.task_scheduler {
        notes.push_str("Run `php artisan schedule:run` every minute.\n");
    }
    if request.reverb {
        notes.push_str("Run `php artisan reverb:start` separately and configure its public endpoint before building assets.\n");
    }
    if request.scout {
        recipe.push_str("ENV SCOUT_DRIVER=typesense\n");
        notes.push_str("Configure Typesense on the target.\n");
    }
    if request.s3_storage {
        recipe.push_str("ENV FILESYSTEM_DISK=s3\n");
        notes.push_str("Configure the S3 bucket and credentials on the target.\n");
    }
    Ok((recipe, notes))
}

pub(super) fn symfony(root: &Path, request: &CreateSymfonyProjectRequest) -> Result<()> {
    write(
        root,
        &php(&request.php_version, PhpApp::Symfony(request.project_type))?,
        &format!(
            "Configure APP_SECRET and DATABASE_URL for {:?} on the target. Keep secrets outside the build.\n",
            request.database
        ),
    )
}

fn create(path: &Path, content: &str) -> Result<()> {
    fs::File::create_new(path)?.write_all(content.as_bytes())?;
    Ok(())
}

fn write(root: &Path, recipe: &str, notes: &str) -> Result<()> {
    let github = root.join(".github");
    let workflows = github.join("workflows");
    for dir in [&github, &workflows] {
        if let Err(error) = fs::create_dir(dir)
            && (error.kind() != std::io::ErrorKind::AlreadyExists
                || !dir.symlink_metadata()?.is_dir())
        {
            return Err(error.into());
        }
    }
    let guide = format!("{}\n{notes}", include_str!("Deployment.md"));
    let build = workflow::expand(include_str!("build.yml"));
    let deploy = workflow::expand(include_str!("deploy.yml"));
    let files = [
        ("DEPLOYMENT.md", guide.as_str()),
        ("Containerfile", recipe),
        (".dockerignore", include_str!("ignore.txt")),
        ("renovate.json", include_str!("renovate.json")),
        (".github/workflows/build.yml", build.as_str()),
        (".github/workflows/deploy.yml", deploy.as_str()),
        (
            ".github/workflows/rollback.yml",
            include_str!("rollback.yml"),
        ),
    ];
    // Both builders can prefer a kit-supplied ignore file over .dockerignore.
    // Check every destination before writing, including dangling symlinks.
    for name in files
        .iter()
        .map(|(name, _)| *name)
        .chain([".containerignore", "Containerfile.dockerignore"])
    {
        match root.join(name).symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
            Ok(_) => {
                return Err(ProjectError::GenerationFailed {
                    step: "delivery".into(),
                    detail: format!("Starter kit already supplies {name}"),
                });
            }
        }
    }
    for (name, content) in files {
        create(&root.join(name), content)?;
    }
    Ok(())
}

/// Add the same release channel to the official CLI's completed scaffold.
pub async fn cli(root: &Path, request: &super::laravel_cli::Request) -> Result<()> {
    use super::laravel_cli::Language;
    request.args()?;
    let (mut recipe, notes) = match request.language {
        Language::Php => {
            let options = request
                .php
                .as_ref()
                .ok_or_else(|| ProjectError::InvalidInput("Missing PHP options".into()))?;
            let assets = has_asset_build(root)?;
            let mut recipe = php(
                &options.version,
                PhpApp::Laravel {
                    assets: assets.then_some(JsPackageManager::Npm),
                    octane: request.extensions.as_ref().is_some_and(|e| e.octane),
                },
            )?;
            // --no-node skips local npm and can leave no lock. Build the production assets in CI.
            let deferred_echo = options.node == "no-node"
                && request
                    .extensions
                    .as_ref()
                    .is_some_and(|e| e.broadcast == "reverb");
            if assets && (deferred_echo || !root.join("package-lock.json").try_exists()?) {
                recipe = recipe.replace("npm ci &&", "npm install --ignore-scripts &&");
            }
            if options.database != "default" {
                recipe.push_str(&format!("ENV DB_CONNECTION={}\n", options.database));
            }
            (
                recipe,
                "Configure APP_KEY and the database on the target.\n",
            )
        }
        Language::Rust => (include_str!("rust/Containerfile").into(), NATIVE_NOTES),
        Language::Go => (include_str!("go/Containerfile").into(), NATIVE_NOTES),
    };
    let mut notes = notes.to_owned();
    if let Some(extra) = &request.extensions {
        extra.delivery(request.language, &mut recipe, &mut notes);
    }
    write(root, &recipe, &notes)?;
    // A custom kit may not ignore its .env. Keep generated credentials and
    // SQLite data out of both the initial commit and future commits.
    let ignore = root.join(".gitignore");
    match ignore.symlink_metadata() {
        Ok(meta) if !meta.is_file() => {
            return Err(ProjectError::InvalidInput(
                "Expected a regular .gitignore".into(),
            ));
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(ignore)?;
    writeln!(
        file,
        "\n/.env\n/database/database.sqlite*\n/storage/**/database.sqlite*"
    )?;
    drop(file);
    git_init::git_init(root).await
}

const NATIVE_NOTES: &str = "Use laravel dev locally. Configure APP_KEY, APP_URL and DATABASE_URL on the target. Use /up for health checks.\n";

#[cfg(test)]
mod tests;

#[cfg(test)]
mod choices;
