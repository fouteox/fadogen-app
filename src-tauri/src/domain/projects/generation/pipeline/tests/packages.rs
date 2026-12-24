use super::*;
#[tokio::test]
async fn a_garage_the_pod_will_carry_asks_nothing_of_a_native_garage() {
    // On a platform with no native Garage the bucket cannot be created
    // at generation time: no native binary exists to create it, and the
    // member's own initialization creates the one this `.env` names
    // (ADR 0025). The step requires the package, writes the `.env`, and
    // runs no native `garage` at all, which no test host has installed.
    let project = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join(".env"), "APP_NAME=test\n").unwrap();
    let mut request = base_request();
    request.s3_storage = true;
    let runner = ScriptedCommands::new().oks(1);
    let ports = EnvServicePorts {
        db_port: None,
        db_server_version: None,
        redis_port: None,
        typesense_port: None,
        garage_s3_port: None,
        garage_in_pod: true,
    };

    crate::domain::projects::generation::steps::packages::install_packages(
        &runner,
        &test_tooling(),
        &request,
        &ports,
        project.path(),
        "https://test.dev.localhost",
        &silent_emitter(),
    )
    .await
    .expect("no native Garage is needed");

    assert_eq!(runner.steps(), ["packages:s3"]);
    let env = std::fs::read_to_string(project.path().join(".env")).unwrap();
    assert!(env.contains("AWS_ENDPOINT=http://127.0.0.1:3900"), "{env}");
    assert!(env.contains("AWS_BUCKET="), "{env}");
}

/// Runs the package step alone on an empty `.env` and returns what it
/// wrote there.
async fn packages_env(
    runner: &ScriptedCommands,
    request: &CreateLaravelProjectRequest,
    ports: &EnvServicePorts,
) -> String {
    let project = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join(".env"), "").unwrap();
    crate::domain::projects::generation::steps::packages::install_packages(
        runner,
        &test_tooling(),
        request,
        ports,
        project.path(),
        "https://myapp.dev.localhost",
        &silent_emitter(),
    )
    .await
    .expect("the package step runs on scripted commands");
    std::fs::read_to_string(project.path().join(".env")).unwrap()
}

/// The `KEY=value` lines of a block, the page's or the one the
/// generation's writer appends: one line per key, never quoted.
fn env_pairs(text: &str) -> std::collections::BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

#[tokio::test]
async fn the_garage_page_offers_the_generated_s3_block_but_its_project_choices() {
    let mut request = base_request();
    request.s3_storage = true;
    let ports = EnvServicePorts {
        db_port: None,
        db_server_version: None,
        redis_port: None,
        typesense_port: None,
        garage_s3_port: Some(3910),
        // Spares the test a native Garage to create the bucket in: the
        // `.env` the step writes is the same either way.
        garage_in_pod: true,
    };
    let written = env_pairs(&packages_env(&ScriptedCommands::new().oks(1), &request, &ports).await);

    // The page knows no project: which disk is the default is the
    // project's choice, and the bucket is its own to name.
    let mut expected = written;
    expected.remove("FILESYSTEM_DISK");
    expected.insert("AWS_BUCKET".into(), "your-bucket-name".into());
    let block = crate::domain::services::garage::credentials::for_port(3910);
    assert_eq!(env_pairs(&block.env_string), expected);
}

#[tokio::test]
async fn the_typesense_page_offers_the_generated_scout_block_but_its_project_choices() {
    let mut request = base_request();
    request.scout = true;
    let ports = EnvServicePorts {
        db_port: None,
        db_server_version: None,
        redis_port: None,
        typesense_port: Some(8109),
        garage_s3_port: None,
        garage_in_pod: false,
    };
    let written = env_pairs(&packages_env(&ScriptedCommands::new().oks(2), &request, &ports).await);

    // The page knows no project: whether Scout indexes through a queue
    // is the project's choice, true only where a worker runs, and the
    // prefix of its collections is its own.
    let mut expected = written;
    expected.remove("SCOUT_QUEUE");
    expected.remove("SCOUT_PREFIX");
    let block = crate::domain::services::typesense::credentials::for_port(8109);
    assert_eq!(env_pairs(&block.env_string), expected);
}

/// Runs the package step of a request with Reverb in a project holding
/// `manifest`, when there is one, and returns the commands with the
/// `package.json` they leave.
async fn install_reverb(
    kit: StarterKit,
    manifest: Option<&str>,
) -> (
    Vec<crate::domain::projects::generation::scripted_commands::RecordedCommand>,
    Option<serde_json::Value>,
) {
    let project = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join(".env"), "").unwrap();
    let path = project.path().join("package.json");
    if let Some(manifest) = manifest {
        std::fs::write(&path, manifest).unwrap();
    }
    let mut request = base_request();
    request.reverb = true;
    request.starter_kit = kit;
    let runner = ScriptedCommands::new().oks(2);
    crate::domain::projects::generation::steps::packages::install_packages(
        &runner,
        &test_tooling(),
        &request,
        &EnvServicePorts {
            db_port: None,
            db_server_version: None,
            redis_port: None,
            typesense_port: None,
            garage_s3_port: None,
            garage_in_pod: false,
        },
        project.path(),
        "https://test.dev.localhost",
        &silent_emitter(),
    )
    .await
    .unwrap();
    let manifest = std::fs::read(path)
        .ok()
        .map(|bytes| serde_json::from_slice(&bytes).unwrap());
    (runner.calls(), manifest)
}

#[tokio::test]
async fn reverb_installs_every_package_the_broadcasting_installer_imports() {
    // `install:broadcasting` writes the imports by what `package.json`
    // names, whether or not the project started from a kit.
    for (kit, dependency, adapter) in [
        (StarterKit::React, "react", Some("@laravel/echo-react")),
        (StarterKit::Vue, "vue", Some("@laravel/echo-vue")),
        (StarterKit::None, "axios", None),
    ] {
        let manifest = format!(r#"{{"dependencies":{{"{dependency}":"^19"}}}}"#);
        let (calls, manifest) = install_reverb(kit, Some(&manifest)).await;
        let installed = &manifest.unwrap()["devDependencies"];
        for name in ["laravel-echo", "pusher-js"].into_iter().chain(adapter) {
            assert!(installed[name].is_string(), "{kit:?} {name}");
        }
        let js = calls.last().unwrap();
        assert_eq!(js.program, "/tools/vp/bin/vp");
        assert_eq!(js.args, ["install"], "{kit:?}");
    }
}

#[tokio::test]
async fn reverb_leaves_a_project_without_javascript_alone() {
    let (calls, manifest) = install_reverb(StarterKit::Custom, None).await;
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(manifest, None);
}

#[tokio::test]
async fn reverb_is_required_through_the_composer_of_the_app() {
    // The command starts Composer itself, by its name when it is given no
    // path, and reports a success when there is none.
    let (calls, _) = install_reverb(StarterKit::None, None).await;
    assert!(
        calls[0]
            .args
            .contains(&"--composer=/tools/composer.phar".to_string()),
        "{:?}",
        calls[0].args
    );
}

#[tokio::test]
async fn scout_comes_with_the_client_of_the_engine_its_env_names() {
    let mut request = base_request();
    request.scout = true;
    let ports = EnvServicePorts {
        db_port: None,
        db_server_version: None,
        redis_port: None,
        typesense_port: None,
        garage_s3_port: None,
        garage_in_pod: false,
    };
    let runner = ScriptedCommands::new().oks(2);
    let env = packages_env(&runner, &request, &ports).await;
    assert!(env.contains("SCOUT_DRIVER=typesense"), "{env}");
    let require = &runner.calls()[0].args;
    for package in [
        "laravel/scout",
        "typesense/typesense-php",
        "php-http/curl-client",
    ] {
        assert!(require.iter().any(|arg| arg == package), "{require:?}");
    }
}
