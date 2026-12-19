use super::super::PhpOptions;
use super::*;
use crate::domain::projects::generation::steps::{migrations, proxies, vite};

impl LaravelExtensions {
    pub(super) fn composer_packages(&self) -> Vec<&'static str> {
        let mut dependencies = Vec::new();
        if self.search != "default" {
            dependencies.push("laravel/scout");
        }
        match self.search.as_str() {
            "typesense" => dependencies.extend(["typesense/typesense-php", "php-http/curl-client"]),
            "algolia" => dependencies.push("algolia/algoliasearch-client-php"),
            "meilisearch" => dependencies.extend([
                "meilisearch/meilisearch-php",
                "http-interop/http-factory-guzzle",
            ]),
            _ => {}
        }
        if matches!(self.disk.as_str(), "garage" | "s3") {
            dependencies.push("league/flysystem-aws-s3-v3:^3.0");
        }
        if self.queue_connection == "beanstalkd" {
            dependencies.push("pda/pheanstalk");
        }
        if self.cache_store == "dynamodb"
            || self.session_driver == "dynamodb"
            || self.queue_connection == "sqs"
            || matches!(self.mailer.as_str(), "ses" | "roundrobin")
        {
            dependencies.push("aws/aws-sdk-php");
        }
        match self.mailer.as_str() {
            "resend" => dependencies.push("resend/resend-php"),
            "postmark" | "roundrobin" => {
                dependencies.extend(["symfony/postmark-mailer", "symfony/http-client"])
            }
            _ => {}
        }
        dependencies
    }
}

// The broadcasting installer writes imports even with --without-node.
// Keep a deployable package.json when the user skipped local Node entirely.
pub(super) fn echo_manifest(content: &str) -> Result<String> {
    let mut manifest: serde_json::Value =
        serde_json::from_str(content).map_err(|e| invalid(&e.to_string()))?;
    let has = |package: &str| {
        ["dependencies", "devDependencies"]
            .iter()
            .any(|key| manifest[*key].get(package).is_some())
    };
    let mut packages = vec![("laravel-echo", "^2.6.3"), ("pusher-js", "^8.6.0")];
    if has("vue") {
        packages.push(("@laravel/echo-vue", "^2.6.3"));
    } else if has("react") {
        packages.push(("@laravel/echo-react", "^2.6.3"));
    }
    packages.retain(|(name, _)| !has(name));
    if packages.is_empty() {
        return Ok(content.into());
    }
    let dev = manifest
        .as_object_mut()
        .ok_or_else(|| invalid("Invalid package.json"))?
        .entry("devDependencies")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| invalid("Invalid devDependencies"))?;
    for (name, version) in packages {
        dev.insert(name.into(), version.into());
    }
    serde_json::to_string_pretty(&manifest)
        .map(|s| s + "\n")
        .map_err(|e| invalid(&e.to_string()))
}

impl Installation<'_> {
    pub(super) async fn php(
        &self,
        runner: &impl CommandRunner,
        extra: &LaravelExtensions,
        options: &PhpOptions,
        values: &mut Vec<(&'static str, String)>,
    ) -> Result<()> {
        let tooling = self.tooling.ok_or_else(|| invalid("Missing PHP tooling"))?;
        let root = self.root;
        if let Some(db) = self.request.database()
            && let (driver, Some(port)) = env_config::laravel_database(db)
        {
            values.extend([
                ("DB_CONNECTION", driver.to_owned()),
                ("DB_HOST", "127.0.0.1".into()),
                ("DB_PORT", self.ports.db_port.unwrap_or(port).to_string()),
                ("DB_DATABASE", env_config::database_name(self.url)),
                ("DB_USERNAME", "root".into()),
                ("DB_PASSWORD", String::new()),
            ]);
        }
        if matches!(extra.mailer.as_str(), "smtp" | "failover") {
            values.extend([
                ("MAIL_HOST", "127.0.0.1".into()),
                ("MAIL_PORT", "1025".into()),
            ]);
        }
        let dependencies = extra.composer_packages();
        if !dependencies.is_empty() {
            let mut args = vec!["require", "--with-all-dependencies", "--no-interaction"];
            args.extend(dependencies);
            runner
                .run(
                    tooling.composer_command(root, &args),
                    "Laravel packages",
                    Some(self.emitter),
                )
                .await?;
        }
        if extra.horizon {
            packages::install_horizon(runner, tooling, root, self.emitter).await?;
        }
        if extra.octane {
            packages::install_octane(runner, tooling, root, self.emitter).await?;
        }
        if extra.broadcast == "reverb" {
            let cmd = tooling.artisan_command(
                root,
                &[
                    "install:broadcasting",
                    "--reverb",
                    "--without-node",
                    "--no-interaction",
                ],
            );
            runner
                .run(cmd, "Laravel Reverb", Some(self.emitter))
                .await?;
            let manifest = root.join("package.json");
            if manifest.is_file() {
                let content = std::fs::read_to_string(&manifest)?;
                let updated = echo_manifest(&content)?;
                if updated != content {
                    std::fs::write(manifest, updated)?;
                }
                values.extend([
                    ("VITE_REVERB_APP_KEY", r#""${REVERB_APP_KEY}""#.into()),
                    ("VITE_REVERB_HOST", r#""${REVERB_HOST}""#.into()),
                    ("VITE_REVERB_PORT", r#""${REVERB_PORT}""#.into()),
                    ("VITE_REVERB_SCHEME", r#""${REVERB_SCHEME}""#.into()),
                ]);
            }
        }
        if extra.search != "default" {
            let cmd = tooling.artisan_command(
                root,
                &[
                    "vendor:publish",
                    "--provider=Laravel\\Scout\\ScoutServiceProvider",
                    "--no-interaction",
                ],
            );
            runner.run(cmd, "Laravel Scout", Some(self.emitter)).await?;
        }
        packages::update_project_env(root, values, "Laravel configuration").await?;
        if root.join("bootstrap/app.php").is_file() {
            proxies::configure_trusted_proxies(root).await?;
        }
        vite::configure_https(root, &tooling.server_cert, &tooling.server_key).await?;
        if extra.broadcast == "reverb"
            && options.node != "no-node"
            && root.join("package.json").is_file()
        {
            for args in [
                vec!["install", "--ignore-scripts"],
                vec!["run", "--if-present", "build"],
            ] {
                let mut npm = crate::infra::command::silent_cmd(if cfg!(windows) {
                    "npm.cmd"
                } else {
                    "npm"
                });
                npm.current_dir(root).env("PATH", self.path).args(args);
                runner.run(npm, "Laravel Echo", Some(self.emitter)).await?;
            }
        }
        // Never run an existing project's migrations as a side effect of --force.
        if self.native.is_some() && !options.force {
            migrations::run_migrations(runner, tooling, root, self.emitter).await?;
        }
        if extra.scheduler {
            let path = root.join("composer.json");
            let mut json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)
                .map_err(|e| invalid(&e.to_string()))?;
            let scripts = json
                .as_object_mut()
                .ok_or_else(|| invalid("Invalid composer.json"))?
                .entry("scripts")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .ok_or_else(|| invalid("Invalid Composer scripts"))?;
            if scripts
                .insert(
                    "fadogen:schedule".into(),
                    "@php artisan schedule:work".into(),
                )
                .is_some()
            {
                return Err(invalid("The starter already defines fadogen:schedule"));
            }
            std::fs::write(
                path,
                serde_json::to_string_pretty(&json).map_err(|e| invalid(&e.to_string()))? + "\n",
            )?;
        }
        Ok(())
    }
}
