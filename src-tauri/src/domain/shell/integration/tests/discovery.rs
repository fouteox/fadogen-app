use super::*;

#[test]
fn detects_the_shell_from_its_path() {
    assert_eq!(Shell::from_path(Path::new("/bin/bash")), Shell::Bash);
    assert_eq!(
        Shell::from_path(Path::new("/opt/homebrew/bin/zsh")),
        Shell::Zsh
    );
    assert_eq!(
        Shell::from_path(Path::new("/usr/local/bin/fish")),
        Shell::Fish
    );
    assert_eq!(
        Shell::from_path(Path::new("/opt/homebrew/bin/nu")),
        Shell::Nu
    );
}

/// The shells that read `~/.profile` as login shells, listed one by
/// one: a shell unknown to the list may not read it.
#[test]
fn the_sh_family_is_a_closed_list() {
    for name in ["sh", "dash", "ksh", "mksh", "yash"] {
        let path = Path::new("/bin").join(name);
        assert_eq!(Shell::from_path(&path), Shell::Sh, "{name}");
    }
}

#[test]
fn any_other_shell_is_uncovered_under_its_name() {
    for name in ["tcsh", "pwsh", "xonsh", "elvish", "bashful"] {
        let path = Path::new("/usr/local/bin").join(name);
        assert_eq!(
            Shell::from_path(&path),
            Shell::Uncovered(name.to_string()),
            "{name}"
        );
    }
}

/// bash and zsh ship with macOS: integrating them unasked would
/// rewrite the startup files of a shell the user did not choose.
#[test]
fn only_fish_and_nushell_are_integrated_besides_the_login_shell() {
    let bin = TempDir::new().unwrap();
    for name in [
        "bash", "zsh", "sh", "dash", "ksh", "mksh", "yash", "fish", "nu", "tcsh",
    ] {
        install_script(bin.path(), name, "#!/bin/sh\n");
    }
    let path = bin.path().as_os_str();
    let fish = (Shell::Fish, bin.path().join("fish"));
    let nu = (Shell::Nu, bin.path().join("nu"));

    for login in [
        Shell::Zsh,
        Shell::Bash,
        Shell::Sh,
        Shell::Uncovered("tcsh".into()),
    ] {
        assert_eq!(
            installed_shells(&login, path),
            vec![fish.clone(), nu.clone()],
            "{login:?}"
        );
    }
    assert_eq!(installed_shells(&Shell::Fish, path), vec![nu]);
    assert_eq!(installed_shells(&Shell::Nu, path), vec![fish]);
}

#[test]
fn a_shell_missing_from_the_path_is_not_integrated() {
    let bin = TempDir::new().unwrap();
    install_script(bin.path(), "fish", "#!/bin/sh\n");
    std::fs::write(bin.path().join("nu"), "not executable").unwrap();

    assert_eq!(
        installed_shells(&Shell::Zsh, bin.path().as_os_str()),
        vec![(Shell::Fish, bin.path().join("fish"))]
    );
    assert_eq!(installed_shells(&Shell::Zsh, OsStr::new("")), vec![]);
}
