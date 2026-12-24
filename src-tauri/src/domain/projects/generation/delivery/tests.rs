use super::*;
use std::fs;

#[test]
fn laravel_recreates_storage_without_copying_uploads_or_cached_data() {
    let dir = tempfile::tempdir().unwrap();
    let recipe = php(
        "8.4",
        PhpApp::Laravel {
            assets: None,
            octane: false,
        },
    )
    .unwrap();
    write(dir.path(), &recipe, "").unwrap();
    let ignore = fs::read_to_string(dir.path().join(".dockerignore")).unwrap();
    for pattern in ["storage/app/*", "storage/framework/cache/*"] {
        assert!(ignore.lines().any(|line| line == pattern));
    }
    let before_install = recipe.split_once("RUN composer install").unwrap().0;
    let mkdir = before_install
        .lines()
        .find(|line| line.starts_with("RUN mkdir -p "))
        .unwrap();
    for path in [
        "storage/app/private",
        "storage/app/public",
        "storage/framework/cache/data",
    ] {
        assert!(mkdir.split_whitespace().any(|arg| arg == path));
    }
}

#[test]
fn each_asset_tool_uses_its_own_lock_and_keeps_node_out_of_production() {
    for (manager, install, build) in [
        (JsPackageManager::Npm, "npm ci", "npm run build"),
        (
            JsPackageManager::Pnpm,
            "pnpm install --frozen-lockfile",
            "pnpm run build",
        ),
        (
            JsPackageManager::Yarn,
            "yarn install --immutable",
            "yarn run build",
        ),
        (
            JsPackageManager::Bun,
            "bun install --frozen-lockfile",
            "bun run build",
        ),
    ] {
        for octane in [false, true] {
            let recipe = php(
                "8.4",
                PhpApp::Laravel {
                    assets: Some(manager),
                    octane,
                },
            )
            .unwrap();
            let (builder, runtime) = recipe.split_once("FROM base AS runtime").unwrap();
            assert!(builder.contains("8.4.28-frankenphp-v5.2.4"));
            assert!(builder.find("composer install").unwrap() < builder.find(install).unwrap());
            assert!(builder.find(install).unwrap() < builder.find(build).unwrap());
            assert!(!runtime.contains("node_modules"));
            assert_eq!(runtime.contains("octane:start"), octane);
            assert!(!recipe.contains("config:cache"));
        }
    }
}

#[test]
fn only_webapp_compiles_asset_mapper_and_php_only_starters_skip_node() {
    for kind in [
        SymfonyProjectType::Webapp,
        SymfonyProjectType::Api,
        SymfonyProjectType::Microservice,
    ] {
        let recipe = php("8.5", PhpApp::Symfony(kind)).unwrap();
        assert_eq!(
            recipe.contains("asset-map:compile"),
            kind == SymfonyProjectType::Webapp
        );
        assert!(recipe.contains("APP_ENV=prod "));
        assert!(
            recipe.find("disable_dotenv true").unwrap() < recipe.find("composer install").unwrap()
        );
        assert!(!recipe.contains("node:"));
    }
    let custom = PhpApp::Laravel {
        assets: None,
        octane: false,
    };
    assert!(php("8.2", custom).unwrap().contains("8.2.37-fpm-nginx-"));
    assert!(
        php(
            "8.2",
            PhpApp::Laravel {
                assets: None,
                octane: true
            }
        )
        .is_err()
    );
    assert!(!php("8.3", custom).unwrap().contains("node:"));
    assert!(php("8.4\nRUN injected", custom).is_err());
}

#[test]
fn a_custom_kit_cannot_redirect_generated_workflows_or_lose_its_own_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Containerfile");
    fs::write(&path, "custom").unwrap();
    assert!(write(dir.path(), "generated", "").is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "custom");
    #[cfg(unix)]
    {
        let other = tempfile::tempdir().unwrap();
        let kit = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(other.path(), kit.path().join(".github")).unwrap();
        assert!(write(kit.path(), "generated", "").is_err());
        assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
    }
}

fn workflow_file(root: &Path, name: &str) -> yaml_rust2::Yaml {
    let source = fs::read_to_string(root.join(format!(".github/workflows/{name}.yml"))).unwrap();
    yaml_rust2::YamlLoader::load_from_str(&source)
        .unwrap()
        .remove(0)
}

#[test]
fn the_build_publishes_its_commit_and_rollback_reuses_deploy_without_building() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "FROM scratch", "").unwrap();
    let build = workflow_file(root, "build");
    let jobs = &build["jobs"];
    let steps = jobs["build"]["steps"].as_vec().unwrap();
    let publish = &steps.last().unwrap()["with"];
    assert_eq!(publish["file"].as_str(), Some("./Containerfile"));
    assert_eq!(publish["push"].as_bool(), Some(true));
    assert_eq!(
        publish["tags"].as_str(),
        Some("${{ steps.image.outputs.name }}:${{ github.sha }}")
    );
    assert_eq!(jobs["deploy"]["needs"].as_str(), Some("build"));
    assert_eq!(
        jobs["deploy"]["uses"].as_str(),
        Some("./.github/workflows/deploy.yml")
    );
    let rollback = workflow_file(root, "rollback");
    assert_eq!(rollback["jobs"].as_hash().unwrap().len(), 1);
    assert_eq!(rollback["jobs"]["rollback"]["uses"], jobs["deploy"]["uses"]);
    assert_eq!(
        rollback["jobs"]["rollback"]["with"]["revision"].as_str(),
        Some("${{ inputs.revision }}")
    );
}

#[cfg(unix)]
#[test]
fn build_normalizes_the_registry_path_with_portable_shell_syntax() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "FROM scratch", "").unwrap();
    let build = workflow_file(root, "build");
    let step = &build["jobs"]["build"]["steps"][0];
    let output = root.join("output");
    let status = std::process::Command::new("/bin/sh")
        .arg("-ec")
        .arg(step["run"].as_str().unwrap())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GITHUB_REPOSITORY", "Alice/Shop")
        .env("GITHUB_OUTPUT", &output)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        fs::read_to_string(output).unwrap(),
        "name=ghcr.io/alice/shop\n"
    );
}

#[cfg(unix)]
#[test]
fn rollback_sends_only_the_previous_image_and_rejects_non_commit_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "FROM scratch", "").unwrap();
    let deploy = workflow_file(root, "deploy");
    let step = &deploy["jobs"]["deploy"]["steps"][0];
    assert_eq!(
        step["env"]["REVISION"].as_str(),
        Some("${{ inputs.revision || github.sha }}")
    );
    crate::shared::test_exec::write_executable(
        &root.join("ssh"),
        "#!/bin/sh\nfor arg do last=$arg; done\necho \"$last\"\n",
        0o700,
    );
    let mut command = std::process::Command::new("bash");
    command
        .arg("-c")
        .arg(step["run"].as_str().unwrap())
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
        .env("RUNNER_TEMP", root)
        .env("GITHUB_REPOSITORY", "Alice/Shop")
        .env("GITHUB_SHA", "a".repeat(40))
        .env("FADOGEN_TUNNEL", "false")
        .env("FADOGEN_HOST", "example.org")
        .env("FADOGEN_PORT", "22")
        .env("FADOGEN_DEPLOY_KEY", "test")
        .env("FADOGEN_SSH_KNOWN_HOSTS", "test");
    let previous = "b".repeat(40);
    let result = command.env("REVISION", &previous).output().unwrap();
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        format!("ghcr.io/alice/shop:{previous}\n")
    );
    for invalid in [
        "",
        "latest",
        "deadbeef",
        "$(echo bad)",
        "HEAD; echo bad",
        &"a".repeat(39),
        &"a".repeat(41),
        &"G".repeat(40),
        &format!("{previous}\n"),
    ] {
        let result = command.env("REVISION", invalid).output().unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
    }
}

#[test]
fn a_failed_installation_leaves_every_existing_kit_file_and_no_partial_release() {
    let files = [
        "DEPLOYMENT.md",
        "Containerfile",
        ".dockerignore",
        "renovate.json",
        ".github/workflows/build.yml",
        ".github/workflows/deploy.yml",
        ".github/workflows/rollback.yml",
    ];
    for conflict in files {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let existing = root.join(conflict);
        fs::create_dir_all(existing.parent().unwrap()).unwrap();
        fs::write(&existing, "kit").unwrap();
        assert!(write(root, "generated", "").is_err());
        assert_eq!(fs::read_to_string(existing).unwrap(), "kit");
        for name in files {
            if name != conflict {
                assert!(
                    !root.join(name).exists(),
                    "{name} left after conflict on {conflict}"
                );
            }
        }
    }
}

#[test]
fn a_kit_cannot_change_which_ignore_file_the_builder_reads() {
    for override_name in [".containerignore", "Containerfile.dockerignore"] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(override_name), "").unwrap();
        assert!(
            write(dir.path(), "FROM scratch", "").is_err(),
            "{override_name}"
        );
    }
}

#[test]
fn build_and_rollback_cannot_publish_or_deploy_each_others_revisions() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "FROM scratch", "").unwrap();
    let build = workflow_file(dir.path(), "build");
    let deploy = workflow_file(dir.path(), "deploy");
    let rollback = workflow_file(dir.path(), "rollback");
    let publish = &build["jobs"]["build"];
    assert_eq!(publish["permissions"]["packages"].as_str(), Some("write"));
    assert!(publish["if"].as_str().unwrap().contains("default_branch"));
    assert!(
        deploy["jobs"]["deploy"]["if"]
            .as_str()
            .unwrap()
            .contains("default_branch")
    );
    assert_eq!(
        build["jobs"]["deploy"]["with"]["revision"].as_str(),
        Some("${{ github.sha }}")
    );
    assert_eq!(
        deploy["on"]["workflow_call"]["inputs"]["revision"]["required"].as_bool(),
        Some(true)
    );
    assert_eq!(
        rollback["jobs"]["rollback"]["if"].as_str(),
        Some("inputs.revision != ''")
    );
    assert_eq!(rollback["on"].as_hash().unwrap().len(), 1);
    assert_eq!(
        rollback["on"]["workflow_dispatch"]["inputs"]["revision"]["required"].as_bool(),
        Some(true)
    );
    assert_eq!(
        deploy["concurrency"]["cancel-in-progress"].as_bool(),
        Some(false)
    );
    for doc in [&deploy, &rollback] {
        assert!(doc["permissions"].as_hash().unwrap().is_empty());
    }
    for step in publish["steps"].as_vec().unwrap() {
        if let Some(action) = step["uses"].as_str() {
            let (_, pin) = action.split_once('@').unwrap();
            assert!(pin.len() == 40 && pin.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        assert!(!format!("{step:?}").contains("FADOGEN_DEPLOY_KEY"));
    }
}

#[test]
fn renovate_includes_the_nonstandard_build_filename_and_pins_actions() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "FROM scratch", "").unwrap();
    let config: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.path().join("renovate.json")).unwrap()).unwrap();
    assert!(
        config["extends"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "helpers:pinGitHubActionDigests")
    );
    assert!(
        config["dockerfile"]["managerFilePatterns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "/^Containerfile$/")
    );
    assert!(
        config.get("enabledManagers").is_none(),
        "keep automatic Composer, npm, Go and Cargo discovery"
    );
}

#[cfg(unix)]
#[test]
fn ssh_failure_fails_the_job_and_cleans_both_temporary_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "FROM scratch", "").unwrap();
    let temp = root.join("runner");
    fs::create_dir(&temp).unwrap();
    let deploy = workflow_file(root, "deploy");
    let script = deploy["jobs"]["deploy"]["steps"][0]["run"]
        .as_str()
        .unwrap();
    crate::shared::test_exec::write_executable(
        &root.join("ssh"),
        r#"#!/bin/sh
set -eu
test "$(cat "$RUNNER_TEMP"/fadogen-ssh.*/key)" = "sample-key"
test "$(cat "$RUNNER_TEMP"/fadogen-ssh.*/known_hosts)" = "sample-host"
exit 42
"#,
        0o700,
    );
    let output = std::process::Command::new("bash")
        .arg("-c")
        .arg(script)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
        .env("RUNNER_TEMP", &temp)
        .env("GITHUB_REPOSITORY", "Owner/Project")
        .env("REVISION", "a".repeat(40))
        .env("FADOGEN_TUNNEL", "false")
        .env("FADOGEN_HOST", "example.org")
        .env("FADOGEN_PORT", "65535")
        .env("FADOGEN_DEPLOY_KEY", "sample-key")
        .env("FADOGEN_SSH_KNOWN_HOSTS", "sample-host")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(42));
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    assert_eq!(temp.read_dir().unwrap().count(), 0);
}

#[tokio::test]
async fn laravel_starters_commit_their_manifests_assets_and_workflows() {
    use super::super::laravel_cli::{Language, Request};
    for (language, manifest, content, command) in [
        (
            Language::Rust,
            "Cargo.toml",
            include_str!("../../fixtures/Cargo.toml"),
            "cargo build --locked",
        ),
        (
            Language::Go,
            "go.mod",
            include_str!("../../fixtures/go.mod"),
            "go build -mod=readonly",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join(manifest), content).unwrap();
        let request = Request {
            language,
            project_name: "blog".into(),
            directory: "sites".into(),
            php: None,
            extensions: None,
        };
        cli(root, &request).await.unwrap();
        let recipe = fs::read_to_string(root.join("Containerfile")).unwrap();
        for part in [
            command,
            "npm run build",
            "SERVER_HOST=0.0.0.0 SERVER_PORT=8080",
            "USER 65532:65532",
        ] {
            assert!(recipe.contains(part), "{part}");
        }
        // The slim image carries no root certificate, and the application
        // reaches its mail, storage and queue providers over HTTPS.
        let runtime = recipe.rsplit_once("\nFROM ").unwrap().1;
        assert!(runtime.contains("ca-certificates"), "{language:?}");
        let repo = gix::open(root).unwrap();
        let tree = repo.head_tree().unwrap();
        for path in [
            manifest,
            "Containerfile",
            ".dockerignore",
            "renovate.json",
            ".github/workflows/build.yml",
            ".github/workflows/deploy.yml",
            ".github/workflows/rollback.yml",
        ] {
            assert!(
                tree.lookup_entry_by_path(path).unwrap().is_some(),
                "missing {path}"
            );
        }
    }
}
