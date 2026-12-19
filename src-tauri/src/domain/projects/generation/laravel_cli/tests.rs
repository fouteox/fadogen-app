use super::*;

fn php() -> Request {
    serde_json::from_value(serde_json::json!({
        "directory":"sites","projectName":"demo","language":"php",
        "php":{"version":"8.4","database":"default","starter":"none","package":"",
        "authentication":"native","teams":false,"classComponents":false,
        "testing":"default","node":"default","boost":"default","force":false}
    }))
    .unwrap()
}

#[test]
fn rust_and_go_never_accept_php_flags() {
    for (language, flag, server) in [
        (Language::Rust, "--rust", ProjectServer::LaravelRust),
        (Language::Go, "--go", ProjectServer::LaravelGo),
    ] {
        let mut request = php();
        request.language = language;
        assert!(request.args().is_err());
        request.php = None;
        assert_eq!(request.args().unwrap(), ["new", "demo", flag]);
        assert_eq!(request.server(), server);
        assert!(!request.force());
    }
}

#[test]
fn installer_defaults_are_omitted_and_values_remain_single_arguments() {
    let mut request = php();
    assert_eq!(request.args().unwrap(), ["new", "demo", "--php"]);
    let p = request.php.as_mut().unwrap();
    p.starter = "custom".into();
    p.package = "team/project:^2".into();
    p.database = "sqlsrv".into();
    p.force = true;
    assert_eq!(
        request.args().unwrap(),
        [
            "new",
            "demo",
            "--php",
            "--database",
            "sqlsrv",
            "--using",
            "team/project:^2",
            "--force"
        ]
    );
    for bad in ["--force", "team/app --npm", "bad", ""] {
        request.php.as_mut().unwrap().package = bad.into();
        assert!(request.args().is_err());
    }
    request.php.as_mut().unwrap().starter = "vue".into();
    request.php.as_mut().unwrap().class_components = true;
    assert!(request.args().is_err());
    request.php.as_mut().unwrap().class_components = false;
    request.project_name = "../bad".into();
    assert!(request.args().is_err());
}

#[test]
fn force_is_recoverable_and_a_failed_install_never_erases_originals() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("demo");
    let staged = dir.path().join("stage");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep"), "original").unwrap();
    assert!(publish(&staged, &target, false).is_err());
    assert!(publish(&staged, &target, true).is_err());
    assert_eq!(fs::read_to_string(target.join("keep")).unwrap(), "original");
    fs::create_dir(&staged).unwrap();
    fs::write(staged.join("artisan"), "").unwrap();
    publish(&staged, &target, true).unwrap();
    assert!(target.join("artisan").is_file());
    assert!(
        dir.path()
            .read_dir()
            .unwrap()
            .flatten()
            .any(|e| e.path().join("original/keep").is_file())
    );
}

/// Enumerate what the form can send. Expected arguments are independent of
/// Request::args, including the absence of every flag in the CLI default case.
fn matrix(mut check: impl FnMut(&Request, &[&str])) {
    let mut count = 0;
    for starter in ["none", "react", "svelte", "vue", "livewire", "custom"] {
        for authentication in ["native", "workos", "none"] {
            for teams in [false, true] {
                if matches!(starter, "none" | "custom") && (authentication != "native" || teams) {
                    continue;
                }
                for classes in [true, false] {
                    if classes && starter != "livewire" {
                        continue;
                    }
                    for database in ["default", "mysql", "mariadb", "pgsql", "sqlite", "sqlsrv"] {
                        for testing in ["default", "pest", "phpunit"] {
                            for node in ["default", "npm", "no-node"] {
                                for boost in ["default", "boost", "no-boost"] {
                                    for force in [true, false] {
                                        let mut request = php();
                                        request.php = Some(PhpOptions {
                                            version: "8.4".into(),
                                            database: database.into(),
                                            starter: starter.into(),
                                            package: "team/kit".into(),
                                            authentication: authentication.into(),
                                            teams,
                                            class_components: classes,
                                            testing: testing.into(),
                                            node: node.into(),
                                            boost: boost.into(),
                                            force,
                                        });
                                        let mut expected =
                                            vec!["new".to_owned(), "demo".into(), "--php".into()];
                                        if database != "default" {
                                            expected.extend(["--database".into(), database.into()]);
                                        }
                                        if starter == "custom" {
                                            expected.extend(["--using".into(), "team/kit".into()]);
                                        } else if starter != "none" {
                                            expected.push(format!("--{starter}"));
                                        }
                                        for (flag, active) in [
                                            ("livewire-class-components", classes),
                                            ("workos", authentication == "workos"),
                                            ("no-authentication", authentication == "none"),
                                            ("teams", teams),
                                            (testing, testing != "default"),
                                            (node, node != "default"),
                                            (boost, boost != "default"),
                                            ("force", force),
                                        ] {
                                            if active {
                                                expected.push(format!("--{flag}"));
                                            }
                                        }
                                        check(
                                            &request,
                                            &expected
                                                .iter()
                                                .map(String::as_str)
                                                .collect::<Vec<_>>(),
                                        );
                                        count += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(count, 10368);
}

#[test]
fn every_php_choice_matches_its_cli_arguments() {
    matrix(|request, expected| assert_eq!(request.args().unwrap(), expected));
}

// The command recorders stand in for package downloads. The official Laravel
// executable resolves starter branches, defaults, migrations and .env itself.
#[cfg(unix)]
#[test]
#[ignore = "Runs Laravel CLI 0.5.5 for every PHP combination. Set LARAVEL_CLI to the verified binary."]
fn compare_php_with_installed_cli() {
    use crate::shared::test_exec::write_executable;
    use std::process::{Command, Stdio};
    let binary = std::env::var_os("LARAVEL_CLI").unwrap();
    let tools = tempfile::tempdir().unwrap();
    let bin = tools.path();
    let version = Command::new(&binary)
        .env("LARAVEL_CLI_UPDATE_ATTEMPTED", "1")
        .arg("--version")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        "Laravel CLI 0.5.5"
    );
    let script = r#"#!/bin/sh
set -eu
name=${0##*/}
echo "$name $*" >> "$HOME/trace"
case "$name $1" in
  'php -r') printf '%s\n' ctype filter hash mbstring openssl session tokenizer pdo pdo_sqlite pdo_mysql pdo_pgsql pdo_sqlsrv ;;
  'composer create-project')
    mkdir -p "$3/database" "$3/tests/Feature" "$3/tests/Unit" "$3/bootstrap"
    cd "$3"
    printf 'APP_NAME=Laravel\nAPP_URL=http://localhost\nDB_CONNECTION=sqlite\n' > .env
    cp .env .env.example
    touch artisan
    echo '{"require":{},"require-dev":{},"scripts":{}}' > composer.json
    echo '{"scripts":{"build":"vite build"}}' > package.json ;;
  'php --version') echo 'PHP 8.5.0' ;;
  'composer --version') echo 'Composer version 2.9.4' ;;
  'npm --version') echo '11.0.0' ;;
esac
"#;
    for tool in ["php", "composer", "npm"] {
        write_executable(&bin.join(tool), script, 0o700);
    }
    let run = |args: &[&str]| {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        if args.contains(&"--force") {
            fs::create_dir(root.join("demo")).unwrap();
        }
        let result = Command::new(&binary)
            .env_clear()
            .env("HOME", root)
            .env("TMPDIR", root)
            .env("LARAVEL_CLI_UPDATE_ATTEMPTED", "1")
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .stdin(Stdio::null())
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{args:?} {result:?}");
        let trace = fs::read_to_string(root.join("trace"))
            .unwrap()
            .replace(root.to_str().unwrap(), "<home>");
        (trace, fs::read_to_string(root.join("demo/.env")).unwrap())
    };
    matrix(|request, expected| {
        let args = request.args().unwrap();
        assert_eq!(args, expected);
        let (trace, env) = run(&args);
        let php = request.php.as_ref().unwrap();
        let db = if php.database == "default" {
            "sqlite"
        } else {
            php.database.as_str()
        };
        assert!(
            env.lines()
                .any(|line| line == format!("DB_CONNECTION={db}")),
            "{args:?} {env}"
        );
        assert_eq!(
            trace.contains("npm run build"),
            php.node != "no-node",
            "{args:?}"
        );
        assert_eq!(
            trace.contains("require laravel/boost"),
            php.boost != "no-boost",
            "{args:?}"
        );
        assert_eq!(
            trace.contains("require pestphp/pest "),
            php.testing != "phpunit",
            "{args:?}"
        );
        let package = match php.starter.as_str() {
            "none" => "laravel/laravel".to_owned(),
            "custom" => php.package.clone(),
            kit => {
                let prefix = if php.authentication == "none" {
                    "blank-"
                } else {
                    ""
                };
                let components = if php.class_components {
                    ":dev-components"
                } else {
                    ""
                };
                let branch = match (php.authentication.as_str(), php.teams) {
                    ("workos", true) => ":dev-workos-teams",
                    ("workos", false) => ":dev-workos",
                    (_, true) => ":dev-teams",
                    _ => "",
                };
                format!("laravel/{prefix}{kit}-starter-kit{components}{branch}")
            }
        };
        assert!(
            trace.contains(&format!("composer create-project {package} ")),
            "{args:?} {trace}"
        );
    });
}

#[test]
#[ignore = "Checks the published Laravel CLI help and non-PHP validation. Set LARAVEL_CLI."]
fn every_installer_option_is_reachable_and_php_flags_are_rejected_elsewhere() {
    use std::{collections::BTreeSet, process::Command};
    let binary = std::env::var_os("LARAVEL_CLI").unwrap();
    let run = |args: &[&str]| {
        Command::new(&binary)
            .env("LARAVEL_CLI_UPDATE_ATTEMPTED", "1")
            .args(args)
            .output()
            .unwrap()
    };
    let help = run(&["new", "--help"]);
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout).unwrap();
    let flags: BTreeSet<_> = help
        .lines()
        .filter_map(|line| line.split_whitespace().find(|word| word.starts_with("--")))
        .filter(|flag| *flag != "--help")
        .collect();
    let mut implemented = BTreeSet::from(["--rust".to_owned(), "--go".to_owned()]);
    matrix(|request, _| {
        implemented.extend(
            request
                .args()
                .unwrap()
                .into_iter()
                .filter(|arg| arg.starts_with("--"))
                .map(str::to_owned),
        );
    });
    assert_eq!(flags, implemented.iter().map(String::as_str).collect());
    for flag in flags.difference(&BTreeSet::from(["--rust", "--go", "--php"])) {
        for language in ["--rust", "--go"] {
            let mut args = vec!["new", "demo", language, *flag];
            match *flag {
                "--database" => args.push("sqlite"),
                "--using" => args.push("team/kit"),
                _ => {}
            }
            let output = run(&args);
            assert!(!output.status.success(), "{args:?}");
            let diagnostic = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                diagnostic.contains("only applies to PHP"),
                "{args:?} {diagnostic}"
            );
        }
    }
}

#[tokio::test]
async fn skipping_local_node_keeps_production_builds_usable_with_and_without_a_lock() {
    for locked in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut request = php();
        let options = request.php.as_mut().unwrap();
        options.node = "no-node".into();
        options.database = "sqlsrv".into();
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"build":"vite build"}}"#,
        )
        .unwrap();
        if locked {
            fs::write(root.join("package-lock.json"), "{}").unwrap();
        }
        super::super::delivery::cli(root, &request).await.unwrap();
        let recipe = fs::read_to_string(root.join("Containerfile")).unwrap();
        assert_eq!(recipe.contains("npm ci &&"), locked);
        assert_eq!(recipe.contains("npm install --ignore-scripts &&"), !locked);
        assert!(recipe.contains("ENV DB_CONNECTION=sqlsrv"));
        assert!(!root.join("node_modules").exists());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn non_interactive_installer_errors_reach_the_creation_form() {
    use super::super::process::{CommandRunner, SpawningCommands};
    use super::super::scripted_commands::silent_emitter;
    let mut command = std::process::Command::new("/bin/sh");
    command.args([
        "-c",
        r#"echo '{"success":false,"error":"unknown kit"}'; exit 1"#,
    ]);
    let result = SpawningCommands
        .run(command, "laravel new", Some(&silent_emitter()))
        .await;
    assert!(matches!(
        result,
        Err(ProjectError::GenerationFailed { step, detail })
            if step == "laravel new" && detail == "unknown kit"
    ));
}
