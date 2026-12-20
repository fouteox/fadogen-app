use super::*;
use DevelopmentIssue::*;
use std::fs;
use std::path::Path;
use tempfile::{TempDir, tempdir};

pub(super) const URL: &str = "https://shop.dev.localhost";
pub(super) const ENV: &str =
    "APP_ENV=local\nAPP_KEY=12345678901234567890123456789012\nAPP_URL=https://shop.dev.localhost\n";

pub(super) fn write(root: &Path, file: &str, body: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

fn laravel(settings: &str) -> TempDir {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "artisan", "");
    write(root, "vendor/autoload.php", "");
    write(
        root,
        "composer.json",
        r#"{"require":{"laravel/framework":"^13"},"scripts":{"dev":["@php artisan dev"]}}"#,
    );
    write(root, ".env", &format!("{ENV}{settings}"));
    dir
}

pub(super) fn read(root: &Path) -> DevelopmentPlan {
    discover(root, URL, &[]).summary
}

#[test]
fn artisan_and_vite_are_independent_and_never_serve_a_second_site() {
    let dir = laravel("QUEUE_CONNECTION=database\nDB_CONNECTION=sqlite");
    let root = dir.path();
    write(root, "database/database.sqlite", "");
    write(
        root,
        "routes/console.php",
        "Schedule::command('report')->daily();",
    );
    write(
        root,
        "package.json",
        r#"{"scripts":{"dev":"vp dev","build":"vp build","dev:server":"php artisan serve","dev:queue":"php artisan queue:listen"}}"#,
    );
    fs::create_dir(root.join("node_modules")).unwrap();
    let plan = read(root);
    assert_eq!(plan.tools, ["dev:vite", "dev:queue", "dev:scheduler"]);
    assert!(plan.issues.is_empty());
    let manual = [
        ("assets".into(), "npm run dev".into()),
        ("emails".into(), "php artisan queue:work --tries=2".into()),
    ];
    let custom = discover(root, URL, &manual);
    assert_eq!(custom.summary.tools, ["dev:scheduler", "assets", "emails"]);
    assert_eq!(custom.launches.len(), 1);
}

#[test]
fn queue_selection_tracks_env_with_no_secret_in_the_report() {
    for q in ["sync", "null", "(null)", "background", "deferred", ""] {
        let dir = laravel(&format!("QUEUE_CONNECTION={q}"));
        assert!(read(dir.path()).tools.is_empty(), "{q}");
    }
    let dir = laravel(
        "QUEUE_DRIVER=redis\nQUEUE_CONNECTION=sync\nexport QUEUE_CONNECTION=\"redis\" # override\nREDIS_PASSWORD=secret42",
    );
    let root = dir.path();
    assert_eq!(read(root).tools, ["dev:queue"]);
    write(root, "vendor/laravel/horizon/composer.json", "{}");
    if !cfg!(windows) {
        assert_eq!(read(root).tools, ["dev:horizon"]);
    }
    write(
        root,
        ".env",
        &format!("{ENV}QUEUE_CONNECTION=redis\nREDIS_PORT=secret42"),
    );
    let report = read(root);
    assert_eq!(report.issues, [RedisConfig]);
    assert!(report.tools.is_empty());
    assert!(!serde_json::to_string(&report).unwrap().contains("secret42"));
}

#[test]
fn invalid_local_settings_block_artisan_and_are_rechecked() {
    let dir = laravel("");
    let root = dir.path();
    write(root, "app/Console/Kernel.php", "$schedule->job(new Tick);");
    for (settings, issue) in [
        ("APP_ENV=local\nAPP_KEY=", MissingKey),
        ("APP_ENV=production\nAPP_KEY=secret", UnsafeEnvironment),
        ("APP_ENV=local\nAPP_KEY=\"unclosed", InvalidEnv),
        ("APP_ENV=local\nBAD KEY=x", InvalidEnv),
        ("APP_ENV=local\nAPP_KEY=\u{24}{UNDEFINED}", MissingKey),
    ] {
        write(root, ".env", settings);
        let report = read(root);
        assert!(report.tools.is_empty(), "{settings}");
        assert!(report.issues.contains(&issue), "{report:?}");
    }
    fs::remove_file(root.join(".env")).unwrap();
    assert!(read(root).issues.contains(&MissingEnv));
    write(root, ".env", &format!("{ENV}APP_URL=http://localhost"));
    let report = read(root);
    assert_eq!(report.tools, ["dev:scheduler"]);
    assert_eq!(report.issues, [UrlMismatch]);
    write(root, "bootstrap/cache/config.php", "");
    assert!(read(root).issues.contains(&CachedConfig));
    assert!(read(root).tools.is_empty());
}

#[test]
fn php_assets_respect_package_manager_and_skip_aggregates() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    for script in [
        "vite build",
        "vite preview",
        "npm run build",
        "concurrently vite worker",
        "php artisan serve",
        "echo vite",
        "vite && echo done",
        "vite & php artisan serve",
        "vite --version",
        "webpack serve --help",
        "mix watch --version",
        "tailwindcss --watch -h",
    ] {
        write(
            root,
            "package.json",
            &format!(r#"{{"scripts":{{"dev":"{script}"}}}}"#),
        );
        assert_eq!(read(root).issues, [], "{script}");
        assert!(read(root).tools.is_empty(), "{script}");
    }
    write(
        root,
        "package.json",
        r#"{"scripts":{"dev":"vite --host localhost"}}"#,
    );
    assert_eq!(read(root).issues, [MissingDependencies]);
    fs::create_dir(root.join("node_modules")).unwrap();
    for (lock, manager) in [
        ("pnpm-lock.yaml", "pnpm"),
        ("bun.lock", "bun"),
        ("bun.lockb", "bun"),
        ("yarn.lock", "yarn"),
        ("package-lock.json", "npm"),
    ] {
        write(root, lock, "");
        let p = discover(root, URL, &[]);
        assert_eq!(p.summary.tools, ["dev:vite"]);
        assert!(matches!(p.launches[0].command, ToolCommand::Script{manager:m,..} if m==manager));
        fs::remove_file(root.join(lock)).unwrap();
    }
    write(root, "yarn.lock", "");
    write(root, "package-lock.json", "");
    assert_eq!(read(root).issues, [AmbiguousManager]);
    write(
        root,
        "package.json",
        r#"{"packageManager":"pnpm@10.0.0","scripts":{"watch":"mix watch"}}"#,
    );
    assert_eq!(read(root).tools, ["dev:assets"]);
    write(root, "package.json", "{");
    assert_eq!(read(root).issues, [InvalidPackage]);
}

#[test]
fn php_without_artisan_is_not_laravel_and_never_executes_manifest_code() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "index.php", "<?php throw new Exception();");
    write(
        root,
        "composer.json",
        r#"{"scripts":{"dev":"php artisan queue:work"}}"#,
    );
    assert_eq!(read(root), DevelopmentPlan::default());
}

#[test]
fn the_fadogen_composer_schedule_is_enough_even_before_the_first_task() {
    let dir = laravel("QUEUE_CONNECTION=sync");
    let root = dir.path();
    write(
        root,
        "composer.json",
        r#"{"require":{"laravel/framework":"^13"},"scripts":{"fadogen:schedule":"@php artisan schedule:work"}}"#,
    );
    assert_eq!(read(root).tools, ["dev:scheduler"]);
    write(
        root,
        "composer.json",
        r#"{"require":{"laravel/framework":"^12"},"scripts":{"dev":["php artisan serve","php artisan schedule:work"]}}"#,
    );
    assert_eq!(read(root).tools, ["dev:scheduler"]);
}

#[test]
fn local_integrations_are_independent_and_the_managed_proxy_has_no_second_reverb() {
    let dir = laravel("");
    let root = dir.path();
    for file in [
        "vendor/laravel/reverb/composer.json",
        "vendor/inertiajs/inertia-laravel/composer.json",
        "bootstrap/ssr/ssr.mjs",
        "vendor/laravel/pail/composer.json",
    ] {
        write(root, file, "");
    }
    let base = format!(
        "{ENV}BROADCAST_CONNECTION=reverb\nREVERB_PORT=8080\nREVERB_APP_ID=a\nREVERB_APP_KEY=b\nREVERB_APP_SECRET=secret\n"
    );
    for (host, expected) in [
        ("localhost", true),
        ("reverb.dev.localhost", false),
        ("example.org", false),
    ] {
        write(root, ".env", &format!("{base}REVERB_HOST={host}"));
        let plan = read(root);
        assert_eq!(plan.tools.iter().any(|t| t == "dev:reverb"), expected);
        assert!(plan.tools.iter().any(|t| t == "dev:ssr"));
        assert_eq!(plan.tools.iter().any(|t| t == "dev:pail"), !cfg!(windows));
    }
    write(
        root,
        ".env",
        &format!("{base}REVERB_HOST=127.0.0.1\nREVERB_SERVER_PORT=invalid"),
    );
    assert!(read(root).issues.contains(&ReverbConfig));
}

#[test]
fn messenger_uses_dev_overrides_and_ignores_sync_and_production() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "bin/console", "");
    write(root, "vendor/autoload.php", "");
    write(
        root,
        "composer.json",
        r#"{"require":{"symfony/messenger":"^7.2"}}"#,
    );
    write(
        root,
        "config/packages/messenger.yaml",
        "framework:\n    messenger:\n        transports:\n            async: '%env(MESSENGER_TRANSPORT_DSN)%'",
    );
    write(root, ".env", "APP_ENV=dev\nMESSENGER_TRANSPORT_DSN=sync://");
    assert!(read(root).tools.is_empty());
    write(
        root,
        ".env.dev.local",
        "MESSENGER_TRANSPORT_DSN=redis://localhost:6379/messages",
    );
    assert_eq!(read(root).tools, ["dev:messenger"]);
    write(root, ".env.local", "APP_ENV=prod");
    assert_eq!(read(root).issues, [UnsafeEnvironment]);
}

#[test]
fn a_bad_manifest_does_not_hide_the_queue_and_a_bad_env_does_not_hide_vite() {
    let dir = laravel("QUEUE_DRIVER=redis");
    let root = dir.path();
    write(root, "package.json", "[");
    assert_eq!(read(root).tools, ["dev:queue"]);
    write(
        root,
        "package.json",
        r#"{"scripts":{"dev":"vite","dev:vite":"vite --config local.js"}}"#,
    );
    fs::create_dir(root.join("node_modules")).unwrap();
    write(root, ".env", "BAD KEY=secret");
    let result = discover(root, URL, &[]);
    assert_eq!(result.summary.tools, ["dev:vite"]);
    assert_eq!(result.summary.issues, [InvalidEnv]);
    assert!(matches!(
        result.launches[0].command,
        ToolCommand::Script {
            script: "dev:vite",
            vite: false,
            ..
        }
    ));
}

#[test]
fn database_queue_needs_local_configuration_and_nonzero_ports() {
    for (values, ok) in [
        ("DB_CONNECTION=sqlite", false),
        ("DB_CONNECTION=mysql\nDB_DATABASE=shop\nDB_PORT=3306", true),
        ("DB_CONNECTION=pgsql\nDB_DATABASE=shop\nDB_PORT=0", false),
        ("DB_URL=mysql://example.org/shop", false),
        ("DB_URL=mysql://localhost/shop", true),
        (
            "DB_CONNECTION=mysql\nDB_HOST=remote.example\nDB_DATABASE=shop",
            false,
        ),
    ] {
        let dir = laravel(&format!("QUEUE_CONNECTION=database\n{values}"));
        let report = read(dir.path());
        assert_eq!(!report.tools.is_empty(), ok, "{values}");
        assert_eq!(report.issues.contains(&DatabaseConfig), !ok);
    }
}

#[test]
fn discovery_rejects_excessive_expansion_and_non_regular_env_files() {
    let dir = laravel("QUEUE_CONNECTION=redis");
    let root = dir.path();
    let mut raw = format!("{ENV}QUEUE_CONNECTION=redis\nA=one\n");
    for _ in 0..20 {
        raw.push_str("A=${A}${A}\n");
    }
    write(root, ".env", &raw);
    assert_eq!(read(root).issues, [InvalidEnv]);
    fs::remove_file(root.join(".env")).unwrap();
    fs::create_dir(root.join(".env")).unwrap();
    assert_eq!(read(root).issues, [Unreadable]);
}

#[test]
fn the_default_laravel_cipher_requires_32_bytes() {
    let dir = laravel("QUEUE_CONNECTION=redis\nAPP_KEY=abcdefghijklmnop");
    assert_eq!(read(dir.path()).issues, [MissingKey]);
}

#[test]
fn connection_urls_must_match_the_driver_and_stay_local_after_overrides() {
    for (driver, key, wrong) in [
        ("redis", "REDIS_URL", "https://localhost/"),
        ("redis", "REDIS_URL", "redis://127.0.0.1:0"),
        (
            "redis",
            "REDIS_URL",
            "redis://localhost?host=external.example",
        ),
        ("database", "DB_URL", "redis://localhost"),
        (
            "database",
            "DB_URL",
            "pgsql://localhost/db?host=remote.example",
        ),
        ("database", "DB_URL", "mysql://localhost/shop?port=oops"),
        ("database", "DB_URL", "postgres://localhost/shop?port=0"),
    ] {
        let dir = laravel(&format!("QUEUE_CONNECTION={driver}\n{key}={wrong}"));
        assert!(read(dir.path()).tools.is_empty(), "{wrong}");
    }
    for host in ["LOCALHOST", "[::1]", "127.0.0.2"] {
        let dir = laravel(&format!("QUEUE_CONNECTION=redis\nREDIS_HOST={host}"));
        assert_eq!(read(dir.path()).tools, ["dev:queue"]);
    }
}

#[test]
fn a_production_symfony_env_cannot_be_replaced_by_a_dev_only_file() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "bin/console", "");
    write(root, "vendor/autoload.php", "");
    write(
        root,
        "composer.json",
        r#"{"require":{"symfony/messenger":"^7.2"}}"#,
    );
    write(
        root,
        "config/packages/messenger.yaml",
        "framework:\n    messenger:\n        transports:\n            async: '%env(MESSENGER_TRANSPORT_DSN)%'",
    );
    write(
        root,
        ".env",
        "APP_ENV=prod\nMESSENGER_TRANSPORT_DSN=redis://localhost",
    );
    write(root, ".env.dev.local", "APP_ENV=dev");
    assert_eq!(read(root).issues, [UnsafeEnvironment]);
    write(
        root,
        ".env",
        "APP_ENV=dev\nMESSENGER_TRANSPORT_DSN=redis://localhost",
    );
    write(root, ".env.local.php", "<?php return [];");
    assert_eq!(read(root).issues, [CachedConfig]);
}

#[test]
fn backed_by_local_dependencies_only() {
    let dir = laravel("QUEUE_CONNECTION=beanstalkd\nBEANSTALKD_QUEUE_HOST=localhost");
    let root = dir.path();
    assert_eq!(read(root).issues, [QueueConfig]);
    write(root, "vendor/pda/pheanstalk/composer.json", "{}");
    assert_eq!(read(root).tools, ["dev:queue"]);
    write(
        root,
        ".env",
        &format!(
            "{ENV}QUEUE_CONNECTION=sync\nBROADCAST_CONNECTION=reverb\nREVERB_HOST=localhost\nREVERB_PORT=8080\nREVERB_APP_ID=a\nREVERB_APP_KEY=b\nREVERB_APP_SECRET=secret"
        ),
    );
    assert_eq!(read(root).issues, [ReverbConfig]);
}

#[test]
fn explicit_laravel_dev_and_fadogen_schedule_are_not_started_twice() {
    let dir = laravel("QUEUE_CONNECTION=redis");
    let root = dir.path();
    write(
        root,
        "routes/console.php",
        "Schedule::call(fn () => null)->daily();",
    );
    write(root, "vendor/laravel/pail/composer.json", "{}");
    write(root, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
    fs::create_dir(root.join("node_modules")).unwrap();
    for command in ["php artisan dev", "composer dev", "composer run dev"] {
        let manual = [
            ("stack".into(), command.into()),
            ("tasks".into(), "composer fadogen:schedule".into()),
        ];
        assert_eq!(
            discover(root, URL, &manual).summary.tools,
            ["stack", "tasks"]
        );
    }
}

#[test]
fn a_manual_worker_replaces_only_the_same_connection_and_queue() {
    let dir = laravel("QUEUE_CONNECTION=redis\nREDIS_QUEUE=main");
    for (args, replaces) in [
        ("--tries=1", true),
        ("--tries 3", true),
        (
            "--sleep 2 --timeout 120 --memory 512 redis --queue main",
            true,
        ),
        ("--tries 3 database --queue main", false),
        ("--name emails --queue emails --tries 3", false),
        ("redis --queue='main,emails' --max-jobs 25", true),
        ("redis", true),
        ("database --queue=main", false),
        ("redis --queue=main,emails", true),
        ("--queue emails", false),
        ("--queue=emails", false),
        ("--queue=main", true),
        ("database", false),
    ] {
        let manual = [("emails".into(), format!("php artisan queue:work {args}"))];
        let plan = discover(dir.path(), URL, &manual);
        assert_eq!(plan.launches.is_empty(), replaces, "{args}");
    }
}

#[test]
fn a_manual_composer_script_can_already_own_the_scheduler() {
    let dir = laravel("QUEUE_CONNECTION=sync");
    let root = dir.path();
    write(
        root,
        "composer.json",
        r#"{"require":{"laravel/framework":"^13"},"scripts":{"dev":["php artisan schedule:work"],"schedule":"@php artisan schedule:work","other":"@php artisan about"}}"#,
    );
    for command in [
        "composer dev",
        "composer run dev",
        "composer run-script schedule",
    ] {
        assert_eq!(
            discover(root, URL, &[("managed".into(), command.into())])
                .summary
                .tools,
            ["managed"]
        );
    }
    assert_eq!(
        discover(root, URL, &[("info".into(), "composer other".into())])
            .summary
            .tools,
        ["dev:scheduler", "info"]
    );
}

#[test]
fn clients_of_the_shared_reverb_server_do_not_bind_a_second_server() {
    let dir = laravel(
        "BROADCAST_CONNECTION=reverb\nREVERB_HOST=127.0.0.1\nREVERB_PORT=8080\nREVERB_SCHEME=http\nREVERB_APP_ID=1001\nREVERB_APP_KEY=laravel-fadogen\nREVERB_APP_SECRET=secret",
    );
    write(dir.path(), "vendor/laravel/reverb/composer.json", "{}");
    assert_eq!(read(dir.path()), DevelopmentPlan::default());
}

#[test]
fn messenger_checks_the_dsn_used_by_the_async_transport() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "bin/console", "");
    write(root, "vendor/autoload.php", "");
    write(
        root,
        "composer.json",
        r#"{"require":{"symfony/messenger":"^7.2"}}"#,
    );
    write(
        root,
        ".env",
        "APP_ENV=dev\nMESSENGER_TRANSPORT_DSN=redis://localhost\nOTHER=redis://remote.example\nLOCAL=redis://localhost",
    );
    for (value, ready) in [
        ("'redis://remote.example/messages'", false),
        ("'%env(OTHER)%'", false),
        ("'%env(LOCAL)%'", true),
        (
            "\n                dsn: '%env(MESSENGER_TRANSPORT_DSN)%'",
            true,
        ),
        ("{ dsn: 'amqp://remote.example' }", false),
        (
            "{ dsn: 'amqp://localhost', options: { host: 'production.example' } }",
            false,
        ),
        (
            "{ dsn: '%env(LOCAL)%', options: { hosts: [redis://remote.example] } }",
            false,
        ),
        (
            "{ dsn: 'amqp://localhost', options: { auto_setup: false } }",
            true,
        ),
        ("'redis://localhost?hosts[]=external.example'", false),
        ("'redis://localhost?dbindex=1'", true),
        ("'amqp://localhost?host=remote.example'", false),
    ] {
        write(
            root,
            "config/packages/messenger.yaml",
            &format!("framework:\n    messenger:\n        transports:\n            async: {value}"),
        );
        let plan = read(root);
        assert_eq!(!plan.tools.is_empty(), ready, "{value}");
        assert_eq!(plan.issues.contains(&QueueConfig), !ready, "{value}");
    }
}

#[test]
fn a_composer_dev_script_owns_only_the_commands_it_runs() {
    let dir = laravel("QUEUE_CONNECTION=redis");
    let root = dir.path();
    write(root, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
    fs::create_dir(root.join("node_modules")).unwrap();
    let manual = [("tools".into(), "composer run dev".into())];
    write(
        root,
        "composer.json",
        r#"{"require":{"laravel/framework":"^13"},"scripts":{"dev":["@php artisan schedule:work"]}}"#,
    );
    assert_eq!(
        discover(root, URL, &manual).summary.tools,
        ["dev:vite", "dev:queue", "tools"]
    );
    write(
        root,
        "composer.json",
        r#"{"require":{"laravel/framework":"^12"},"scripts":{"dev":["npx concurrently \"php artisan queue:listen --tries=1\" \"npm run dev\""]}}"#,
    );
    assert_eq!(discover(root, URL, &manual).summary.tools, ["tools"]);
}

#[test]
fn the_queue_can_select_a_different_database_than_the_application() {
    for (overrides, allowed) in [
        (
            "DB_QUEUE_CONNECTION=mysql\nDB_DATABASE=shop\nDB_HOST=remote.example",
            false,
        ),
        ("DB_QUEUE_CONNECTION=mysql\nDB_HOST=remote.example", false),
        (
            "DB_QUEUE_CONNECTION=custom\nDB_URL=mysql://localhost/shop",
            false,
        ),
        (
            "DB_QUEUE_CONNECTION=pgsql\nDB_DATABASE=jobs\nDB_HOST=localhost",
            true,
        ),
        (
            "DB_CONNECTION=mysql\nDB_QUEUE_CONNECTION=sqlite\nDB_HOST=remote.example",
            true,
        ),
        ("DB_QUEUE_CONNECTION=null", true),
        ("DB_QUEUE_CONNECTION=(null)", true),
        (
            "DB_CONNECTION=mysql\nDB_HOST=remote.example\nDATABASE_URL=mysql://localhost/shop",
            false,
        ),
    ] {
        let dir = laravel(&format!(
            "QUEUE_CONNECTION=database\nDB_CONNECTION=sqlite\n{overrides}"
        ));
        write(dir.path(), "database/database.sqlite", "");
        let plan = read(dir.path());
        assert_eq!(!plan.tools.is_empty(), allowed, "{overrides}");
        assert_eq!(
            plan.issues.contains(&DatabaseConfig),
            !allowed,
            "{overrides}"
        );
    }
    let dir = laravel("QUEUE_CONNECTION=redis\nREDIS_QUEUE_CONNECTION=external");
    assert_eq!(read(dir.path()).issues, [RedisConfig]);
}

#[cfg(not(windows))]
#[test]
fn horizon_needs_a_supervisor_for_the_selected_environment() {
    let dir = laravel("QUEUE_CONNECTION=redis\nAPP_ENV=dev");
    let root = dir.path();
    write(root, "vendor/laravel/horizon/composer.json", "{}");
    assert_eq!(read(root).tools, ["dev:queue"]);
    for (config, tool) in [
        ("'local' => ['supervisor-1' => []]", "dev:queue"),
        ("'dev' => []", "dev:queue"),
        ("'dev' => ['worker' => ['maxProcesses'=>3]]", "dev:horizon"),
        ("'*' => ['worker' => []]", "dev:horizon"),
        ("'dev' => [], '*' => ['worker' => []]", "dev:queue"),
        (
            "// 'dev' => ['worker'=>[]]\n'local'=>['worker'=>[]]",
            "dev:queue",
        ),
    ] {
        write(
            root,
            "config/horizon.php",
            &format!("<?php return ['environments'=>[ {config} ]];"),
        );
        assert_eq!(read(root).tools, [tool], "{config}");
    }
}

#[test]
fn the_php_child_cannot_inherit_a_different_queue_from_the_parent_shell() {
    let dir = laravel("QUEUE_CONNECTION=redis\nREDIS_HOST=localhost\nREDIS_PASSWORD=private");
    let plan = discover(dir.path(), URL, &[]);
    let mut command = std::process::Command::new("php");
    command
        .env("APP_ENV", "production")
        .env("REDIS_URL", "redis://remote.example")
        .env("PHPRC", "local.ini");
    plan.php_environment.apply(&mut command);
    let entries = command
        .get_envs()
        .collect::<std::collections::BTreeMap<_, _>>();
    for key in [
        "APP_ENV",
        "QUEUE_CONNECTION",
        "DB_QUEUE_CONNECTION",
        "REDIS_URL",
        "REDIS_HOST",
    ] {
        assert_eq!(entries.get(std::ffi::OsStr::new(key)), Some(&None));
    }
    assert_eq!(
        entries[std::ffi::OsStr::new("PHPRC")],
        Some(std::ffi::OsStr::new("local.ini"))
    );
    assert!(!format!("{entries:?}").contains("private"));
}

#[test]
fn interpolated_broker_names_also_use_project_values() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "bin/console", "");
    write(root, "vendor/autoload.php", "");
    write(
        root,
        "composer.json",
        r#"{"require":{"symfony/messenger":"^7.2"}}"#,
    );
    write(
        root,
        "config/packages/messenger.yaml",
        "framework:\n    messenger:\n        transports:\n            async: '%env(LOCAL_DSN)%'",
    );
    write(
        root,
        ".env",
        "APP_ENV=dev\nBROKER_HOST=localhost\nENDPOINT=$BROKER_HOST\nLOCAL_DSN=redis://${ENDPOINT}${OPTIONAL_SUFFIX}",
    );
    let plan = discover(root, URL, &[]);
    assert_eq!(plan.summary.tools, ["dev:messenger"]);
    let mut command = std::process::Command::new("php");
    command
        .env("BROKER_HOST", "remote.example")
        .env("OPTIONAL_SUFFIX", ".example");
    plan.php_environment.apply(&mut command);
    let entries = command
        .get_envs()
        .collect::<std::collections::BTreeMap<_, _>>();
    for key in ["ENDPOINT", "BROKER_HOST", "LOCAL_DSN", "OPTIONAL_SUFFIX"] {
        assert_eq!(entries.get(std::ffi::OsStr::new(key)), Some(&None), "{key}");
    }
}

#[test]
fn the_selected_configuration_cache_invalidates_the_dotenv_plan() {
    let dir = laravel("QUEUE_CONNECTION=redis\nAPP_CONFIG_CACHE=bootstrap/cache/production.php");
    let root = dir.path();
    assert_eq!(read(root).tools, ["dev:queue"]);
    write(root, "bootstrap/cache/production.php", "<?php return [];");
    assert_eq!(read(root).issues, [CachedConfig]);
    assert!(read(root).tools.is_empty());
}

#[cfg(not(windows))]
#[test]
fn horizon_must_consume_the_selected_redis_queue() {
    let dir = laravel("QUEUE_CONNECTION=redis\nREDIS_QUEUE=main");
    let root = dir.path();
    write(root, "vendor/laravel/horizon/composer.json", "{}");
    assert_eq!(read(root).tools, ["dev:queue"]);
    for (defaults, local, tool) in [
        ("'default'", "", "dev:queue"),
        ("'main','emails'", "", "dev:horizon"),
        ("'default'", "'queue'=>['main']", "dev:horizon"),
        ("'main'", "'queue'=>['emails']", "dev:queue"),
    ] {
        write(
            root,
            "config/horizon.php",
            &format!(
                "<?php return ['defaults'=>['worker'=>['connection'=>'redis','queue'=>[{defaults}]]], 'environments'=>['local'=>['worker'=>[{local}]]]];"
            ),
        );
        assert_eq!(read(root).tools, [tool]);
    }
}

#[test]
fn another_messenger_receiver_does_not_cover_async() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "bin/console", "");
    write(root, "vendor/autoload.php", "");
    write(
        root,
        "composer.json",
        r#"{"require":{"symfony/messenger":"^7.2"}}"#,
    );
    write(
        root,
        "config/packages/messenger.yaml",
        "framework:\n    messenger:\n        transports:\n            async: '%env(LOCAL_DSN)%'",
    );
    write(root, ".env", "APP_ENV=dev\nLOCAL_DSN=redis://localhost");
    for (args, owns) in [
        ("notifications", false),
        ("notifications async", true),
        ("async --limit=100", true),
        ("--all", true),
        ("--all --exclude-receivers=async", false),
    ] {
        let manual = [(
            "worker".into(),
            format!("php bin/console messenger:consume {args}"),
        )];
        assert_eq!(
            discover(root, URL, &manual).launches.is_empty(),
            owns,
            "{args}"
        );
    }
}
