//! Exercise independent project switches together, including partial installations.
use super::tests::read;
use super::tests::{ENV, URL, write};
use super::*;
use std::fs;
use tempfile::tempdir;

#[test]
fn laravel_php_prerequisites_are_independent_across_the_stack() {
    let mut cases = 0;
    for switches in 0..64 {
        let vendor = switches & 1 != 0;
        let node = switches & 2 != 0;
        let manual = switches & 4 != 0;
        let schedule = switches & 8 != 0;
        let pail = switches & 16 != 0;
        let horizon = switches & 32 != 0;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "artisan", "");
        write(
            root,
            "composer.json",
            r#"{"require":{"laravel/framework":"^13"}}"#,
        );
        write(root, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
        write(root, "database/database.sqlite", "");
        if node {
            fs::create_dir(root.join("node_modules")).unwrap();
        }
        for (enabled, file, body) in [
            (vendor, "vendor/autoload.php", ""),
            (
                schedule,
                "routes/console.php",
                "Schedule::command('report')->daily();",
            ),
            (pail, "vendor/laravel/pail/composer.json", "{}"),
            (horizon, "vendor/laravel/horizon/composer.json", "{}"),
        ] {
            if enabled {
                write(root, file, body);
            }
        }
        let custom = if manual {
            vec![("worker".into(), "php artisan queue:work --tries 3".into())]
        } else {
            vec![]
        };
        for driver in [
            "sync",
            "null",
            "background",
            "deferred",
            "database",
            "redis",
            "sqs",
            "other",
        ] {
            for (env, blocked) in [
                ("", None),
                ("APP_ENV=production", Some(UnsafeEnvironment)),
                ("APP_KEY=", Some(MissingKey)),
            ] {
                write(
                    root,
                    ".env",
                    &format!("{ENV}QUEUE_CONNECTION={driver}\n{env}\n"),
                );
                let plan = discover(root, URL, &custom);
                let mut expected = Vec::new();
                if node {
                    expected.push("dev:vite");
                }
                if vendor && blocked.is_none() {
                    if !manual && matches!(driver, "redis" | "database") {
                        expected.push(if horizon && driver == "redis" && !cfg!(windows) {
                            "dev:horizon"
                        } else {
                            "dev:queue"
                        });
                    }
                    if schedule {
                        expected.push("dev:scheduler");
                    }
                    if pail && !cfg!(windows) {
                        expected.push("dev:pail");
                    }
                }
                assert_eq!(
                    plan.launches.iter().map(|l| l.name).collect::<Vec<_>>(),
                    expected,
                    "switches={switches} {driver} {env}"
                );
                if manual {
                    expected.push("worker");
                }
                assert_eq!(plan.summary.tools, expected);
                assert_eq!(plan.summary.issues.contains(&MissingVendor), !vendor);
                assert_eq!(plan.summary.issues.contains(&MissingDependencies), !node);
                if let Some(problem) = blocked {
                    assert!(plan.summary.issues.contains(&problem));
                }
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 1536);
}

#[test]
fn symfony_bridge_installs_and_dotenv_overrides_select_the_actual_consumer() {
    let root = tempdir().unwrap();
    let root = root.path();
    write(root, "bin/console", "");
    write(root, "vendor/autoload.php", "");
    write(
        root,
        "config/packages/messenger.yaml",
        "framework:\n    messenger:\n        transports:\n            async: '%env(MESSENGER_TRANSPORT_DSN)%'",
    );
    write(
        root,
        ".env",
        "APP_ENV=dev\nMESSENGER_TRANSPORT_DSN=sync://\nDATABASE_URL=sqlite:///%kernel.project_dir%/var/app.db",
    );
    let mut cases = 0;
    for package in [
        "symfony/messenger",
        "symfony/doctrine-messenger",
        "symfony/redis-messenger",
        "symfony/amqp-messenger",
        "symfony/symfony",
    ] {
        write(
            root,
            "composer.json",
            &serde_json::json!({"require":{(package):"^7.2"}}).to_string(),
        );
        for (dsn, ready, issue) in [
            ("sync://", false, false),
            ("in-memory://", false, false),
            ("redis://127.0.0.1:6379/messages", true, false),
            ("doctrine://default?auto_setup=0", true, false),
            ("amqp://guest:guest@localhost:5672", true, false),
            ("redis://remote.example", false, true),
        ] {
            for (env, local) in [("dev", true), ("prod", false), ("test", false)] {
                write(root, ".env.local", &format!("APP_ENV={env}"));
                write(
                    root,
                    ".env.dev.local",
                    &format!("MESSENGER_TRANSPORT_DSN={dsn}"),
                );
                let result = read(root);
                assert_eq!(
                    result.tools.contains(&"dev:messenger".into()),
                    ready && local,
                    "{package} {dsn} {env}"
                );
                assert_eq!(
                    result.issues.contains(&UnsafeEnvironment),
                    !local,
                    "{package} {env}"
                );
                assert_eq!(result.issues.contains(&QueueConfig), local && issue);
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 90);
}

#[test]
fn messenger_accepts_both_flex_layouts_but_never_guesses_between_overrides() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "bin/console", "");
    write(root, "vendor/autoload.php", "");
    write(root, "vendor/symfony/messenger/composer.json", "{}");
    write(
        root,
        "composer.json",
        r#"{"require":{"symfony/framework-bundle":"^8.2"}}"#,
    );
    write(
        root,
        ".env",
        "APP_ENV=dev\nMESSENGER_TRANSPORT_DSN=redis://localhost:6379/messages",
    );
    let file = "config/packages/messenger.yaml";
    let nested = "framework:\n    messenger:\n        transports:\n            async: '%env(MESSENGER_TRANSPORT_DSN)%'\n";
    let standalone = "messenger:\n    transports:\n        async: '%env(MESSENGER_TRANSPORT_DSN)%'\n        sync: 'sync://'\n";
    for config in [nested, standalone] {
        write(root, file, config);
        assert_eq!(read(root).tools, ["dev:messenger"]);
        write(root, file, &config.replace("async:", "# async:"));
        assert_eq!(read(root), DevelopmentPlan::default());
        for other in [nested, standalone] {
            let other = other.replace("%env(MESSENGER_TRANSPORT_DSN)%", "redis://remote.example");
            let indented = other.replace('\n', "\n    ");
            write(root, file, &format!("{config}when@dev:\n    {indented}"));
            let report = read(root);
            assert!(report.tools.is_empty());
            assert_eq!(report.issues, [QueueConfig]);
            write(root, file, &format!("{config}when@test:\n    {indented}"));
            assert_eq!(read(root).tools, ["dev:messenger"]);
        }
    }
    write(root, file, &format!("{standalone}{nested}"));
    let report = read(root);
    assert!(report.tools.is_empty());
    assert_eq!(report.issues, [QueueConfig]);
}
