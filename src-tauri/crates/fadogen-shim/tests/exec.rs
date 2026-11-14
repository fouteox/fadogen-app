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
