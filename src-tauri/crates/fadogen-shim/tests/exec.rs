//! Runs the built shim installed as `php` against a fake PHP CLI.

#![cfg(unix)]

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::Command;

/// Records what the real binary received, then exits 7, or kills itself
/// with SIGTERM when its second argument is `kill`.
const FAKE_PHP_CLI: &str = r#"#!/bin/sh
printf '%s' "$$" > "$OUT/pid"
printf '%s' "$1" > "$OUT/arg"
printf '%s' "$PHP_INI_SCAN_DIR" > "$OUT/ini"
printf '%s' "$0" > "$OUT/cli"
[ "$2" = kill ] && kill -TERM $$
exit 7
"#;

/// SIGTERM is 15 on every Unix the app ships on.
const SIGTERM: i32 = 15;

struct Install {
    _root: tempfile::TempDir,
    php: PathBuf,
    storage: PathBuf,
    out: PathBuf,
    config: PathBuf,
}

/// Lays out the shim at `<app>/shell/bin/php`, the directory put on PATH,
/// and the storage it reads: `<app>/bin/php.default` naming 8.4,
/// `<app>/bin/php84/php-cli` and `<app>/config/php/84`.
fn install() -> Install {
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("app data");
    let shims = app.join("shell").join("bin");
    let storage = app.join("bin");
    let config = app.join("config").join("php").join("84");
    let out = root.path().join("out");
    for dir in [&shims, &storage.join("php84"), &config, &out] {
        fs::create_dir_all(dir).unwrap();
    }

    let php = shims.join("php");
    fs::copy(env!("CARGO_BIN_EXE_fadogen-shim"), &php).unwrap();
    fs::write(storage.join("php.default"), "8.4\n").unwrap();

    let cli = storage.join("php84").join("php-cli");
    fs::write(&cli, FAKE_PHP_CLI).unwrap();
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();

    Install {
        _root: root,
        php,
        storage,
        out,
        config,
    }
}

/// The tests run in parallel threads, and each one writes the files it then
/// executes. A fork from another thread can inherit a write descriptor on the
/// shim for the few instants before its own exec closes it, and Linux then
/// refuses to execute that file with ETXTBSY. The window is short, so a retry
/// is enough; any other error still fails the test.
fn spawn(command: &mut Command) -> std::process::Child {
    for _ in 0..50 {
        match command.spawn() {
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            result => return result.unwrap(),
        }
    }
    panic!("the shim stayed busy for a whole second");
}

fn run(install: &Install, args: &[&OsStr]) -> (u32, std::process::ExitStatus) {
    let mut child = spawn(
        Command::new(&install.php)
            .args(args)
            .env("OUT", &install.out)
            .current_dir(&install.out),
    );
    let pid = child.id();
    (pid, child.wait().unwrap())
}

fn recorded(install: &Install, name: &str) -> Vec<u8> {
    fs::read(install.out.join(name)).unwrap()
}

#[test]
fn replaces_itself_with_the_real_binary() {
    let install = install();
    let (pid, _) = run(&install, &[OsStr::new("-v")]);
    assert_eq!(recorded(&install, "pid"), pid.to_string().into_bytes());
}

#[test]
fn forwards_arguments_that_are_not_utf8() {
    let install = install();
    let argument = OsStr::from_bytes(b"caf\xe9.php");
    let (_, status) = run(&install, &[argument]);
    assert_eq!(status.code(), Some(7));
    assert_eq!(recorded(&install, "arg"), argument.as_bytes());
}

#[test]
fn keeps_the_death_signal_of_the_real_binary() {
    let install = install();
    let (_, status) = run(&install, &[OsStr::new("-r"), OsStr::new("kill")]);
    assert_eq!(status.signal(), Some(SIGTERM));
}

#[test]
fn points_php_at_the_version_config_directory() {
    let install = install();
    run(&install, &[OsStr::new("-v")]);
    let expected = format!("{}/", install.config.display());
    assert_eq!(recorded(&install, "ini"), expected.into_bytes());
}

#[test]
fn prefers_the_project_version_over_the_default() {
    let install = install();
    let bin = &install.storage;
    fs::create_dir_all(bin.join("php83")).unwrap();
    fs::copy(
        bin.join("php84").join("php-cli"),
        bin.join("php83").join("php-cli"),
    )
    .unwrap();
    fs::write(install.out.join(".tool-versions"), "php 8.3\n").unwrap();

    run(&install, &[OsStr::new("-v")]);
    let expected = bin.join("php83").join("php-cli");
    assert_eq!(recorded(&install, "cli"), expected.as_os_str().as_bytes());
}

#[test]
fn runs_the_version_the_environment_names_before_the_one_a_parent_pins() {
    let install = install();
    let bin = &install.storage;
    fs::create_dir_all(bin.join("php83")).unwrap();
    fs::copy(
        bin.join("php84").join("php-cli"),
        bin.join("php83").join("php-cli"),
    )
    .unwrap();
    fs::write(install.out.join(".tool-versions"), "php 8.4\n").unwrap();

    run_in(
        &install,
        &install.out,
        &install.out,
        &[OsStr::new("-v")],
        &[(fadogen_shim::projects::VERSION_OVERRIDE, "8.3")],
        b"",
    );
    let expected = bin.join("php83").join("php-cli");
    assert_eq!(recorded(&install, "cli"), expected.as_os_str().as_bytes());
}

/// Records every call, one argument per line and a `--` line after the
/// last. `container inspect` prints the content of `$OUT/running`; any other
/// call keeps its standard input in `$OUT/stdin`, its pid in `$OUT/pid`,
/// and exits 9.
const FAKE_PODMAN: &str = r#"#!/bin/sh
printf '%s\n' "$@" -- >> "$OUT/podman"
if [ "$1 $2" = "container inspect" ]; then
  cat "$OUT/running"
  exit 0
fi
printf '%s' "$$" > "$OUT/pid"
cat > "$OUT/stdin"
exit 9
"#;

/// A project in Container mode at `out`, its member `fadogen-shop-php`
/// mounting it at `/srv/shop`, and a fake `podman` first on the PATH that
/// answers whether the member runs with `running`.
fn container_project(install: &Install, running: &str) -> PathBuf {
    let root = fs::canonicalize(&install.out).unwrap();
    let index = fadogen_shim::projects::Index {
        connection: None,
        projects: vec![fadogen_shim::projects::Project {
            root: root.clone(),
            php: fadogen_shim::projects::Php::Pod {
                engine_root: "/srv/shop".into(),
                container: "fadogen-shop-php".into(),
            },
        }],
    };
    let shell = install.php.parent().unwrap().parent().unwrap();
    fs::write(
        shell.join(fadogen_shim::projects::INDEX_FILE),
        index.render(),
    )
    .unwrap();
    fs::write(root.join(".tool-versions"), "php 8.4\n").unwrap();
    fs::write(install.out.join("running"), running).unwrap();
    let tools = install.out.join("tools");
    fs::create_dir_all(&tools).unwrap();
    let podman = tools.join("podman");
    fs::write(&podman, FAKE_PODMAN).unwrap();
    fs::set_permissions(&podman, fs::Permissions::from_mode(0o755)).unwrap();
    tools
}

/// Runs the shim in `dir` with the fake tools first on the PATH, `stdin` on
/// its standard input, and returns its pid, status and standard error.
fn run_in(
    install: &Install,
    tools: &std::path::Path,
    dir: &std::path::Path,
    args: &[&OsStr],
    env: &[(&str, &str)],
    stdin: &[u8],
) -> (u32, std::process::ExitStatus, String) {
    use std::io::Write;
    use std::process::Stdio;
    let path = format!("{}:/usr/bin:/bin", tools.display());
    let mut command = Command::new(&install.php);
    command
        .args(args)
        .env("OUT", &install.out)
        .env("PATH", path)
        .env_remove("FADOGEN_PHP")
        .env_remove(fadogen_shim::projects::VERSION_OVERRIDE)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env {
        command.env(key, value);
    }
    let mut child = spawn(&mut command);
    let pid = child.id();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    let output = child.wait_with_output().unwrap();
    (
        pid,
        output.status,
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn podman_calls(install: &Install) -> Vec<Vec<String>> {
    String::from_utf8(recorded(install, "podman"))
        .unwrap()
        .split("--\n")
        .filter(|call| !call.is_empty())
        .map(|call| call.lines().map(str::to_string).collect())
        .collect()
}

#[test]
fn a_container_project_runs_php_in_its_member_from_where_the_terminal_is() {
    let install = install();
    let tools = container_project(&install, "true\n");
    let models = install.out.join("app").join("Models");
    fs::create_dir_all(&models).unwrap();

    let (pid, status, _) = run_in(
        &install,
        &tools,
        &models,
        &[OsStr::new("artisan"), OsStr::new("tinker")],
        &[],
        b"echo 1;",
    );

    assert_eq!(status.code(), Some(9));
    assert_eq!(recorded(&install, "pid"), pid.to_string().into_bytes());
    assert_eq!(recorded(&install, "stdin"), b"echo 1;");
    assert_eq!(
        podman_calls(&install),
        vec![
            vec![
                "container",
                "inspect",
                "--format",
                "{{.State.Running}}",
                "fadogen-shop-php"
            ],
            vec![
                "exec",
                "--interactive",
                "--workdir",
                "/srv/shop/app/Models",
                "fadogen-shop-php",
                "env",
                "-u",
                "DB_URL",
                "-u",
                "DATABASE_URL",
                "php",
                "artisan",
                "tinker"
            ],
        ]
    );
    assert!(!install.out.join("cli").exists(), "the host PHP never ran");
}

#[test]
fn composer_runs_as_the_composer_of_the_image() {
    let install = install();
    let tools = container_project(&install, "true\n");
    let wrapper = install.php.parent().unwrap().join("composer");
    fs::write(&wrapper, "#!/usr/bin/env php\n").unwrap();

    run_in(
        &install,
        &tools,
        &install.out,
        &[wrapper.as_os_str(), OsStr::new("install")],
        &[],
        b"",
    );

    assert_eq!(
        podman_calls(&install)[1],
        vec![
            "exec",
            "--interactive",
            "--workdir",
            "/srv/shop",
            "fadogen-shop-php",
            "env",
            "-u",
            "DB_URL",
            "-u",
            "DATABASE_URL",
            "composer",
            "install"
        ]
    );
}

#[test]
fn a_stopped_member_says_what_to_do_and_runs_nothing() {
    let install = install();
    let tools = container_project(&install, "false\n");

    let (_, status, stderr) = run_in(
        &install,
        &tools,
        &install.out,
        &[OsStr::new("-v")],
        &[],
        b"",
    );

    assert_eq!(status.code(), Some(1));
    assert!(
        stderr.contains("fadogen-shop-php is not running") && stderr.contains("FADOGEN_PHP=host"),
        "{stderr}"
    );
    assert_eq!(podman_calls(&install).len(), 1);
    assert!(!install.out.join("cli").exists());
}

#[test]
fn the_host_override_runs_the_php_of_the_host() {
    let install = install();
    let tools = container_project(&install, "true\n");

    let (_, status, _) = run_in(
        &install,
        &tools,
        &install.out,
        &[OsStr::new("-v")],
        &[("FADOGEN_PHP", "host")],
        b"",
    );

    assert_eq!(status.code(), Some(7));
    assert!(!install.out.join("podman").exists(), "podman never ran");
}

#[test]
fn go_uses_the_installed_sdk_without_php_configuration() {
    let install = install();
    let shim = install.php.with_file_name("go");
    fs::copy(&install.php, &shim).unwrap();
    let go = install.storage.join("go/bin/go");
    fs::create_dir_all(go.parent().unwrap()).unwrap();
    fs::write(
        &go,
        "#!/bin/sh\nprintf '%s' \"$1|$GOTOOLCHAIN|$PHP_INI_SCAN_DIR\"\nexit 9\n",
    )
    .unwrap();
    fs::set_permissions(&go, fs::Permissions::from_mode(0o755)).unwrap();
    let output = Command::new(shim)
        .arg("a b")
        .env_remove("PHP_INI_SCAN_DIR")
        .env("GOTOOLCHAIN", "auto")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9));
    assert_eq!(output.stdout, b"a b|auto|");
}
