use super::*;
#[tokio::test]
async fn a_laravel_generation_runs_every_command_in_order_without_a_process() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("test");
    let pipeline = native_pipeline(ScriptedCommands::new().oks(8));

    let generated = pipeline.run(parent.path()).await.unwrap();

    assert_eq!(generated, project);
    let php = "/tools/php84/php-cli";
    let composer = "/tools/composer.phar";
    let pest = project.join("vendor").join("bin").join("pest");
    let pest = pest.to_str().unwrap();
    let expected: Vec<(&str, &str, Vec<String>, &Path)> = vec![
        (
            "scaffold",
            php,
            strings(&[
                composer,
                "create-project",
                "laravel/laravel:^12",
                "test",
                "--no-interaction",
                "--remove-vcs",
                "--prefer-dist",
                "--no-scripts",
            ]),
            parent.path(),
        ),
        (
            "post-root-package-install",
            php,
            strings(&[composer, "run", "post-root-package-install"]),
            &project,
        ),
        (
            "key:generate",
            php,
            strings(&["artisan", "key:generate", "--ansi"]),
            &project,
        ),
        (
            "js-deps",
            "/tools/vp/bin/vp",
            strings(&["install"]),
            &project,
        ),
        (
            "migrations",
            php,
            strings(&["artisan", "migrate", "--force", "--no-interaction"]),
            &project,
        ),
        (
            "testing:remove-phpunit",
            php,
            strings(&[
                composer,
                "remove",
                "phpunit/phpunit",
                "--dev",
                "--no-interaction",
            ]),
            &project,
        ),
        (
            "testing:install-pest",
            php,
            strings(&[
                composer,
                "require",
                "pestphp/pest",
                "pestphp/pest-plugin-laravel",
                "--dev",
                "--no-interaction",
            ]),
            &project,
        ),
        (
            "testing:pest-init",
            php,
            strings(&[pest, "--init"]),
            &project,
        ),
    ];
    let calls = pipeline.runner.calls();
    let recorded: Vec<(&str, &str, Vec<String>, &Path)> = calls
        .iter()
        .map(|call| {
            (
                call.step.as_str(),
                call.program.as_str(),
                call.args.clone(),
                call.current_dir
                    .as_deref()
                    .expect("every command sets its directory"),
            )
        })
        .collect();
    assert_eq!(recorded, expected);
    // The last step commits the tree in process, without a command.
    assert_delivery_committed(&project);

    // Every PHP command loads the php.ini of the project's version.
    let ini_env = crate::infra::paths::php_ini_env(Path::new("/conf/php/8.4"));
    for call in calls.iter().filter(|call| call.program == php) {
        for (key, value) in &ini_env {
            assert_eq!(call.env(key), value.to_str(), "{} {key}", call.step);
        }
        // What it starts by name is the app's, on that same version, which
        // no `.tool-versions` pins yet.
        assert_eq!(call.env("PATH"), Some("/tools/shims:/usr/bin"));
        assert_eq!(call.env("FADOGEN_PHP"), Some("host"));
        assert_eq!(call.env("FADOGEN_PHP_VERSION"), Some("8.4"));
    }

    // The Bun version resolved ahead of the pipeline pins the manager,
    // and the Vite server gets the certificate the tooling names.
    let package = std::fs::read_to_string(project.join("package.json")).unwrap();
    assert!(
        package.contains("\"packageManager\": \"bun@1.2.3\""),
        "{package}"
    );
    let env = std::fs::read_to_string(project.join(".env")).unwrap();
    assert!(
        env.contains("VITE_DEV_SERVER_CERT='/pki/server.crt'"),
        "{env}"
    );
    assert!(
        env.contains("VITE_DEV_SERVER_KEY='/pki/server.key'"),
        "{env}"
    );
}

#[tokio::test]
async fn a_generated_redis_horizon_scout_env_carries_the_slug_prefixes_the_switch_reads() {
    use crate::domain::services::mode::cache_prefixes;
    use crate::domain::services::mode::env_services::{Dialect, lookup};
    use crate::domain::units::catalog::CachePrefixes;

    // The whole chain on the scaffold `composer create-project` leaves,
    // then the `.env` read back the way the switch reads it to copy the
    // project's keys: the prefixes it finds are the ones written.
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("test");
    let mut pipeline = native_pipeline(ScriptedCommands::new().oks(15));
    pipeline.request.queue_service = QueueService::Horizon;
    pipeline.request.queue_backend = QueueBackend::Valkey;
    pipeline.request.scout = true;
    pipeline.app_url = "https://my-app-2.dev.localhost".into();

    pipeline.run(parent.path()).await.unwrap();

    let env = std::fs::read_to_string(project.join(".env")).unwrap();
    let named = |key: &str| lookup(&env, key, Dialect::Laravel);
    assert_eq!(named("REDIS_PREFIX").as_deref(), Some("my-app-2-database-"));
    assert_eq!(
        named("HORIZON_PREFIX").as_deref(),
        Some("my-app-2-horizon:")
    );
    assert_eq!(named("SCOUT_PREFIX").as_deref(), Some("my-app-2_"));
    assert_eq!(named("APP_NAME").as_deref(), Some("Laravel"));
    assert_eq!(named("CACHE_PREFIX"), None);
    assert_eq!(
        cache_prefixes::laravel(&named),
        CachePrefixes::Known(vec![
            "my-app-2-database-".into(),
            "my-app-2-horizon:".into(),
        ])
    );
}

#[tokio::test]
async fn a_custom_php_only_kit_never_gets_a_phantom_javascript_project() {
    for manager in [
        JsPackageManager::Bun,
        JsPackageManager::Npm,
        JsPackageManager::Pnpm,
        JsPackageManager::Yarn,
    ] {
        let parent = tempfile::tempdir().unwrap();
        let project = parent.path().join("test");
        let mut pipeline = native_pipeline(ScriptedCommands::new().oks(4));
        pipeline.runner = pipeline.runner.with_scaffold(|path| {
            seed_scaffolded_tree(path);
            std::fs::remove_file(path.join("package.json")).unwrap();
        });
        pipeline.request.starter_kit = StarterKit::Custom;
        pipeline.request.custom_starter_kit_repo = "team/php-only".into();
        pipeline.request.js_package_manager = manager;
        pipeline.request.testing_framework = TestingFramework::Phpunit;
        pipeline.run(parent.path()).await.unwrap();
        assert_eq!(
            pipeline.runner.steps(),
            [
                "scaffold",
                "post-root-package-install",
                "key:generate",
                "migrations"
            ]
        );
        assert_delivery_committed(&project);
        for name in [
            "package.json",
            "bun.lock",
            "yarn.lock",
            "pnpm-lock.yaml",
            "package-lock.json",
        ] {
            assert!(!project.join(name).exists(), "{manager:?} created {name}");
        }
        assert!(
            !std::fs::read_to_string(project.join("Containerfile"))
                .unwrap()
                .contains("node:")
        );
    }
}

#[tokio::test]
async fn a_kit_runs_the_hooks_it_declares_for_the_installer_before_composer_updates_it() {
    // An official kit finishes itself through a hook the Laravel installer
    // runs once: it removes the kit's own tooling, itself included. Composer
    // would otherwise start it from the first update.
    for testing in [TestingFramework::Pest, TestingFramework::Phpunit] {
        let parent = tempfile::tempdir().unwrap();
        let mut pipeline = native_pipeline(ScriptedCommands::new().oks(12));
        pipeline.runner = pipeline.runner.with_scaffold(|path| {
            seed_scaffolded_tree(path);
            std::fs::write(
                path.join("composer.json"),
                r#"{"extra":{"laravel":{"installer":{"post-create-project":["@php artisan install:features --ansi"]}}}}"#,
            )
            .unwrap();
        });
        pipeline.request.starter_kit = StarterKit::React;
        pipeline.request.testing_framework = testing;
        pipeline.run(parent.path()).await.unwrap();

        let calls = pipeline.runner.calls();
        let steps = pipeline.runner.steps();
        assert_eq!(
            steps[..5],
            [
                "scaffold",
                "post-root-package-install",
                "key:generate",
                "js-deps",
                "kit-hook"
            ]
        );
        assert_eq!(steps.iter().filter(|step| *step == "kit-hook").count(), 1);
        assert_eq!(calls[4].program, "/tools/php84/php-cli");
        assert_eq!(
            calls[4].args,
            ["artisan", "install:features", "--ansi", "--no-interaction"]
        );
    }
}
