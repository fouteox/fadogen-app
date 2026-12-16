use super::*;

#[test]
fn zsh_sources_it_from_zshenv_zprofile_and_zshrc() {
    let home = Path::new("/home/me");
    assert_eq!(
        dirs(home).startup_files(&Shell::Zsh),
        vec![
            home.join(".zshenv"),
            home.join(".zprofile"),
            home.join(".zshrc")
        ]
    );
}

/// zsh has already looked for `.zshenv` in `$HOME` when `~/.zshenv`
/// sets `ZDOTDIR`.
#[test]
fn a_zdotdir_set_by_zshenv_leaves_zshenv_in_home() {
    let home = Path::new("/home/me");
    let zdotdir = home.join(".config/zsh");
    let dirs = ShellDirs {
        zdotdir: Some(zdotdir.clone()),
        ..dirs(home)
    };
    assert_eq!(
        dirs.startup_files(&Shell::Zsh),
        vec![
            home.join(".zshenv"),
            zdotdir.join(".zprofile"),
            zdotdir.join(".zshrc")
        ]
    );
}

/// An exported `ZDOTDIR` is known from the start, and no shell is run.
#[test]
fn an_exported_zdotdir_holds_all_three_files() {
    let zdotdir = Path::new("/xdg/zsh");
    let dirs = ShellDirs::from_env(
        &Shell::Zsh,
        Path::new("/nonexistent/zsh"),
        PathBuf::from("/home/me"),
        &Exported {
            zdotdir: Some(zdotdir.into()),
            ..Exported::default()
        },
        Duration::from_secs(5),
    );
    assert_eq!(
        dirs.startup_files(&Shell::Zsh),
        vec![
            zdotdir.join(".zshenv"),
            zdotdir.join(".zprofile"),
            zdotdir.join(".zshrc")
        ]
    );
}

/// Debian and Ubuntu ship `.profile` and `.bashrc` only.
#[test]
fn bash_never_hides_an_existing_profile() {
    let temp = TempDir::new().unwrap();
    let home = temp.path();
    std::fs::write(home.join(".profile"), "").unwrap();
    std::fs::write(home.join(".bashrc"), "").unwrap();

    assert_eq!(
        dirs(home).startup_files(&Shell::Bash),
        vec![home.join(".profile"), home.join(".bashrc")]
    );
}

#[test]
fn bash_prefers_the_login_file_bash_reads_first() {
    let temp = TempDir::new().unwrap();
    let home = temp.path();
    std::fs::write(home.join(".bash_login"), "").unwrap();
    std::fs::write(home.join(".profile"), "").unwrap();

    assert_eq!(
        dirs(home).startup_files(&Shell::Bash),
        vec![home.join(".bash_login"), home.join(".bashrc")]
    );
}

#[test]
fn bash_creates_bash_profile_when_no_login_file_exists() {
    let temp = TempDir::new().unwrap();
    let home = temp.path();
    assert_eq!(
        dirs(home).startup_files(&Shell::Bash),
        vec![home.join(".bash_profile"), home.join(".bashrc")]
    );
}

#[test]
fn the_sh_family_reads_profile_and_nothing_else_does() {
    let home = Path::new("/home/me");
    assert_eq!(
        dirs(home).startup_files(&Shell::Sh),
        vec![home.join(".profile")]
    );
}

#[test]
fn the_fish_snippet_follows_xdg_config_home() {
    let home = Path::new("/home/me");
    assert_eq!(
        dirs(home).fish_conf(),
        home.join(".config/fish/conf.d/fadogen.fish")
    );
    let dirs = ShellDirs {
        xdg_config_home: Some(PathBuf::from("/xdg")),
        ..dirs(home)
    };
    assert_eq!(dirs.fish_conf(), Path::new("/xdg/fish/conf.d/fadogen.fish"));
}

#[test]
fn zdotdir_comes_from_the_login_shell_when_not_exported() {
    assert_eq!(
        resolve_zdotdir(None, || Some("/home/me/.config/zsh".into())),
        Some(PathBuf::from("/home/me/.config/zsh"))
    );
    assert_eq!(
        resolve_zdotdir(Some("/xdg/zsh".into()), || panic!("no shell needed")),
        Some(PathBuf::from("/xdg/zsh"))
    );
    assert_eq!(resolve_zdotdir(None, || Some("relative".into())), None);
}
