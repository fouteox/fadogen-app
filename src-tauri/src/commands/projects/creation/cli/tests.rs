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
    let repo = gix::open(&actual).unwrap();
    let tree = repo.head_tree().unwrap();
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
}
