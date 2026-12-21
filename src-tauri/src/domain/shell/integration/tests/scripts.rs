use super::*;

/// Sources the env script for `bin` under `path` and returns the PATH.
fn path_after_sourcing(bin: &Path, path: &str) -> String {
    let temp = TempDir::new().unwrap();
    let script = temp.path().join("env");
    std::fs::write(&script, posix_env_script(bin)).unwrap();
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg(r#". "$1" && printf '%s' "$PATH""#)
        .arg("sh")
        .arg(&script)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn the_env_script_prepends_the_bin_directory() {
    let bin = Path::new("/Users/me/Library/Application Support/app/bin");
    assert_eq!(
        path_after_sourcing(bin, "/usr/bin:/bin"),
        format!("{}:/usr/bin:/bin", bin.display())
    );
}

#[test]
fn the_env_script_keeps_a_path_that_starts_with_it() {
    let bin = Path::new("/app/bin");
    assert_eq!(
        path_after_sourcing(bin, "/app/bin:/usr/bin"),
        "/app/bin:/usr/bin"
    );
}

/// A nested login shell on macOS, after `path_helper` moved it back.
#[test]
fn the_env_script_moves_it_back_in_front() {
    let bin = Path::new("/app/bin");
    assert_eq!(
        path_after_sourcing(bin, "/usr/local/bin:/app/bin"),
        "/app/bin:/usr/local/bin:/app/bin"
    );
}

#[test]
fn the_env_script_handles_an_empty_path_and_quotes() {
    let bin = Path::new("/it's here/bin");
    assert_eq!(path_after_sourcing(bin, ""), "/it's here/bin");
}

#[test]
fn the_fish_snippet_moves_the_directory_to_the_front() {
    assert_eq!(
        fish_line(Path::new("/it's/bin")),
        r"fish_add_path --global --move --path '/it\'s/bin'"
    );
}

/// A nushell single-quoted string has no escape for a quote.
#[test]
fn the_nushell_line_takes_a_raw_string_for_a_quote() {
    assert_eq!(
        nu_line(Path::new("/it's/bin")),
        r#"use std/util "path add"; path add r#'/it's/bin'#"#
    );
    assert_eq!(nu_quote(Path::new("/a'#b")), "r##'/a'#b'##");
}

#[test]
fn the_source_line_is_guarded() {
    assert_eq!(source_line(Path::new("/app/shell/env")), LINE);
}

/// Runs the source line of `script` in sh, then prints the PATH.
fn source_in_sh(script: &Path) -> std::process::Output {
    Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("{}\nprintf '%s' \"$PATH\"", source_line(script)))
        .env("PATH", "/usr/bin")
        .output()
        .unwrap()
}

/// App data removed, by `make reset` or by hand, leaves the block behind.
#[test]
fn a_missing_env_script_is_skipped_silently() {
    let temp = TempDir::new().unwrap();
    let output = source_in_sh(&temp.path().join("shell/env"));
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(output.stdout, b"/usr/bin");
}

#[test]
fn a_present_env_script_is_sourced() {
    let temp = TempDir::new().unwrap();
    let script = temp.path().join("it's here").join("env");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, posix_env_script(Path::new("/app/bin"))).unwrap();
    assert_eq!(source_in_sh(&script).stdout, b"/app/bin:/usr/bin");
}

/// The storage beside it holds `caddy` and `cloudflared`, which
/// would shadow the user's own.
#[test]
fn the_env_script_puts_only_the_shims_directory_on_path() {
    let shims = shims();

    let output = source_in_sh(&install_env_script().unwrap());

    let expected = format!("{}:/usr/bin", shims.display());
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
}

#[test]
fn the_fish_snippet_names_the_shims_directory() {
    let shims = shims();
    let temp = TempDir::new().unwrap();
    let conf = temp.path().join("fadogen.fish");

    assert_eq!(install_generated(&conf, &fish_line(&shims)), None);

    assert_eq!(
        std::fs::read_to_string(conf).unwrap(),
        format!("{GENERATED_HEADER}\n{}\n", fish_line(&shims))
    );
}
