use super::*;
use crate::domain::projects::generation::scripted_commands::silent_emitter;
use std::fs;

/// Both sides use the same release, project name, platform and installed tools.
/// Compare framework files, not timestamps, local paths or random application keys.
#[tokio::test]
#[ignore = "Downloads Laravel starters and compiles the applications on an isolated runner"]
async fn compare_real_laravel_starters() {
    let data = tempfile::tempdir().unwrap();
    let storage = std::env::var_os("LARAVEL_TEST_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| data.path().to_owned());
    paths::init_test_app_data_dir(storage);
    let binary = toolchains::laravel::prepare(false).await.unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let language = std::env::var("LARAVEL_TARGET").unwrap();
    let mut request =
        serde_json::json!({"projectName":"demo","directory":"sites","language":language});
    let mut flags = vec!["new", "demo"];
    let files = match language.as_str() {
        "php" => {
            request["php"] = serde_json::json!({
                "version":"8.4","database":"sqlite","starter":"none","package":"",
                "authentication":"native","teams":false,"classComponents":false,
                "testing":"phpunit","node":"no-node","boost":"no-boost","force":false
            });
            flags.extend([
                "--php",
                "--database",
                "sqlite",
                "--phpunit",
                "--no-node",
                "--no-boost",
            ]);
            ["composer.json", "artisan", "routes/web.php"]
        }
        "go" => {
            flags.push("--go");
            ["go.mod", "main.go", "bootstrap/app.go"]
        }
        "rust" => {
            flags.push("--rust");
            ["Cargo.toml", "src/main.rs", "src/app.rs"]
        }
        _ => panic!("Unknown Laravel language"),
    };
    let request: Request = serde_json::from_value(request).unwrap();
    let reference = tempfile::tempdir().unwrap();
    let output = silent_cmd(&binary)
        .current_dir(reference.path())
        .env("LARAVEL_CLI_UPDATE_ATTEMPTED", "1")
        .args(&flags)
        .output()
        .unwrap();
    assert!(output.status.success(), "laravel new failed: {output:?}");
    let expected = reference.path().join("demo");
    let stage = tempfile::tempdir().unwrap();
    let actual = scaffold(&binary, &path, stage.path(), &request, &silent_emitter())
        .await
        .unwrap();
    for file in files.into_iter().chain(["package.json", ".env.example"]) {
        assert_eq!(
            fs::read(expected.join(file)).unwrap(),
            fs::read(actual.join(file)).unwrap(),
            "{file}"
        );
    }
    assert_eq!(server::detect(&actual).await.unwrap(), request.server());
    // Apply real extensions to the same starter only after checking pristine CLI parity.
    use crate::domain::projects::generation::{
        pipeline::EnvServicePorts, process::GenerationTooling,
    };
    let mut request = request;
    let php = request.language == Language::Php;
    request.extensions = Some(
        serde_json::from_value(serde_json::json!({
            "database": if php {None} else {Some("sqlite")},
            "mode":"native","cacheStore":"database","sessionDriver":"file",
            "queueConnection":"sync","valkey":false,"scheduler":true,
            "broadcast":"log","search":"default","disk":"local","mailer":"log",
            "octane":false,"horizon":false,"ssr":false
        }))
        .unwrap(),
    );
    assert_eq!(request.args().unwrap(), flags);
    let tooling = GenerationTooling {
        php_cli: "php".into(),
        php_config_dir: stage.path().to_owned(),
        composer_phar: "composer".into(),
        vp: None,
        server_cert: stage.path().join("cert.pem"),
        server_key: stage.path().join("key.pem"),
    };
    let ports = EnvServicePorts {
        db_port: None,
        db_server_version: None,
        redis_port: None,
        typesense_port: None,
        garage_s3_port: None,
        garage_in_pod: false,
    };
    laravel_cli::extensions::Installation {
        request: &request,
        root: &actual,
        path: &path,
        ports: &ports,
        native: None,
        tooling: php.then_some(&tooling),
        url: "https://demo.dev.localhost",
        emitter: &silent_emitter(),
    }
    .configure(&SpawningCommands)
    .await
    .unwrap();
    let env = fs::read_to_string(actual.join(".env")).unwrap();
    for line in [
        "SESSION_DRIVER=file",
        "CACHE_STORE=database",
        "QUEUE_CONNECTION=sync",
        "APP_URL=https://demo.dev.localhost",
    ] {
        assert!(env.lines().any(|v| v == line), "{line}");
    }
    let database = match request.language {
        Language::Go => "storage/database.sqlite",
        Language::Rust => "storage/app/database.sqlite",
        Language::Php => "database/database.sqlite",
    };
    for task in ["migrate:status", "schedule:list", "cache:clear"] {
        check_command(&actual, request.language, &[task]);
    }
    assert!(fs::metadata(actual.join(database)).unwrap().len() > 0);
    let scripts =
        fs::read_to_string(actual.join(if php { "composer.json" } else { "package.json" }))
            .unwrap();
    assert!(scripts.contains("schedule:work"));
    assert!(php || !scripts.contains("dev:queue"));
    delivery::cli(&actual, &request).await.unwrap();
    let repo = gix::open(&actual).unwrap();
    let tree = repo.head_tree().unwrap();
    assert!(tree.lookup_entry_by_path(database).unwrap().is_none());
    assert!(tree.lookup_entry_by_path(".env").unwrap().is_none());
    for file in [
        "Containerfile",
        "renovate.json",
        ".github/workflows/build.yml",
        ".github/workflows/deploy.yml",
        ".github/workflows/rollback.yml",
    ] {
        assert!(tree.lookup_entry_by_path(file).unwrap().is_some(), "{file}");
    }

    if std::env::var("LARAVEL_TEST_SERVICES").as_deref() == Ok("1") {
        for (engine, port) in [("postgresql", 15432), ("mysql", 13306), ("mariadb", 13307)] {
            eprintln!("Verifying {language} with {engine}, Redis and a real worker");
            if let Some(options) = request.php.as_mut() {
                options.database = if engine == "postgresql" {
                    "pgsql"
                } else {
                    engine
                }
                .into();
            } else {
                let file = if request.language == Language::Go {
                    "bootstrap/app.go"
                } else {
                    "Cargo.toml"
                };
                fs::copy(expected.join(file), actual.join(file)).unwrap();
                fs::copy(expected.join("package.json"), actual.join("package.json")).unwrap();
            }
            fs::copy(expected.join(".env"), actual.join(".env")).unwrap();
            if php {
                fs::copy(expected.join("composer.json"), actual.join("composer.json")).unwrap();
            }
            let extra = request.extensions.as_mut().unwrap();
            if !php {
                extra.database = Some(serde_json::from_value(serde_json::json!(engine)).unwrap());
            }
            extra.queue_connection = "redis".into();
            extra.session_driver = "redis".into();
            extra.cache_store = "redis".into();
            let ports = EnvServicePorts {
                db_port: Some(port),
                redis_port: Some(16379),
                db_server_version: None,
                typesense_port: None,
                garage_s3_port: None,
                garage_in_pod: false,
            };
            laravel_cli::extensions::Installation {
                request: &request,
                root: &actual,
                path: &path,
                ports: &ports,
                native: None,
                tooling: php.then_some(&tooling),
                url: "https://demo.dev.localhost",
                emitter: &silent_emitter(),
            }
            .configure(&SpawningCommands)
            .await
            .unwrap();
            if php {
                check_command(&actual, request.language, &["migrate", "--force"]);
            }
            check_command(&actual, request.language, &["migrate:status"]);
            check_command(&actual, request.language, &["cache:clear"]);
            check_command(
                &actual,
                request.language,
                &["queue:work", "--stop-when-empty"],
            );
        }
    }
}

fn check_command(root: &Path, language: Language, args: &[&str]) {
    let mut command = match language {
        Language::Php => {
            let mut cmd = silent_cmd("php");
            cmd.arg("artisan");
            cmd
        }
        Language::Rust => {
            let mut cmd = silent_cmd("cargo");
            cmd.args(["run", "--quiet", "--"]);
            cmd
        }
        Language::Go => silent_cmd(root.join(if cfg!(windows) { "app.exe" } else { "app" })),
    };
    let result = command.current_dir(root).args(args).output().unwrap();
    assert!(result.status.success(), "{language:?} {args:?}: {result:?}");
}
