use super::*;

/// Writes the startup files of the zsh found by `zsh_in(home)` as
/// the app does.
fn install_for_zsh(home: &Path) {
    let (_root, shell) = zsh_in(home);
    let dirs = ShellDirs::from_env(
        &Shell::Zsh,
        &shell,
        home.to_path_buf(),
        &Exported::default(),
        Duration::from_secs(10),
    );
    install_for(&Shell::Zsh, &dirs).unwrap();
}

/// The first PATH entry `program` prints when run by `args` from
/// `home` under a bare environment.
fn first_path_entry(home: &Path, program: &str, args: &[&str]) -> String {
    let output = Command::new(program)
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", BARE_PATH)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    let path = String::from_utf8(output.stdout).unwrap();
    path.split(':').next().unwrap().to_string()
}

const PRINT_PATH: &str = r#"printf '%s' "$PATH""#;

/// A terminal opens a login or an interactive shell; `zsh -c`, a
/// script run by cron or launchd, and `ssh host command` are
/// neither, and cron runs its jobs under `/bin/sh`, which has
/// already counted a shell level.
#[test]
fn every_zsh_puts_the_shims_directory_first() {
    let shims = shims();
    let home = TempDir::new().unwrap();
    install_for_zsh(home.path());

    for flags in [
        &["-l", "-i", "-c"][..],
        &["-l", "-c"],
        &["-i", "-c"],
        &["-c"],
    ] {
        let args = [flags, &[PRINT_PATH]].concat();
        assert_eq!(
            first_path_entry(home.path(), "zsh", &args),
            shims.display().to_string(),
            "zsh {flags:?}"
        );
    }
    let nested = format!("zsh -c '{PRINT_PATH}'");
    assert_eq!(
        first_path_entry(home.path(), "bash", &["-c", &nested]),
        shims.display().to_string(),
        "bash -c 'zsh -c'"
    );
}

/// zsh looks for `.zshenv` before reading it: a `ZDOTDIR` set there
/// only moves the files read after it.
#[test]
fn a_zdotdir_set_by_zshenv_moves_only_the_later_files() {
    let shims = shims();
    let home = TempDir::new().unwrap();
    let home = home.path();
    let zdotdir = home.join(".config/zsh");
    std::fs::write(
        home.join(".zshenv"),
        "export ZDOTDIR=\"$HOME/.config/zsh\"\n",
    )
    .unwrap();

    install_for_zsh(home);

    for rc in [
        home.join(".zshenv"),
        zdotdir.join(".zprofile"),
        zdotdir.join(".zshrc"),
    ] {
        let content = std::fs::read_to_string(&rc).unwrap();
        assert!(content.contains(FADOGEN_MARKER), "{}", rc.display());
    }
    assert!(!zdotdir.join(".zshenv").exists());
    assert!(!home.join(".zprofile").exists());
    assert!(!home.join(".zshrc").exists());
    for flags in [&["-l", "-i", "-c"][..], &["-c"]] {
        let args = [flags, &[PRINT_PATH]].concat();
        assert_eq!(
            first_path_entry(home, "zsh", &args),
            shims.display().to_string(),
            "zsh {flags:?}"
        );
    }
}
