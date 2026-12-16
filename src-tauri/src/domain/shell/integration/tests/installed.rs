use super::*;

/// A PATH holding a stand-in `fish`, which the app finds and never
/// runs.
fn path_with_fish() -> (TempDir, OsString) {
    let bin = TempDir::new().unwrap();
    install_script(bin.path(), "fish", "#!/bin/sh\nexit 1\n");
    let path = bin.path().as_os_str().to_owned();
    (bin, path)
}

/// A terminal set to run fish directly, from a zsh login shell.
#[test]
fn fish_on_the_path_is_integrated_besides_a_zsh_login_shell() {
    let shims = shims();
    let home = TempDir::new().unwrap();
    let home = home.path();
    let (_zsh_root, zsh) = zsh_in(home);
    let (_bin, path) = path_with_fish();

    let warnings = integrate(
        &zsh,
        &path,
        home,
        &Exported::default(),
        Duration::from_secs(10),
    )
    .unwrap();

    let block = format!(
        "{FADOGEN_MARKER}\n{}\n",
        source_line(&paths::shell_env_script().unwrap())
    );
    assert_eq!(warnings, vec![]);
    for rc in [".zshenv", ".zprofile", ".zshrc"] {
        assert_eq!(
            std::fs::read_to_string(home.join(rc)).unwrap(),
            block,
            "{rc}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(home.join(".config/fish/conf.d/fadogen.fish")).unwrap(),
        format!("{GENERATED_HEADER}\n{}\n", fish_line(&shims))
    );
}

/// A login shell that writes `.profile` and nothing else.
const SH_LOGIN: &str = "/bin/sh";

#[test]
fn nushell_on_the_path_loads_a_file_from_the_directory_it_names() {
    let shims = shims();
    let home = TempDir::new().unwrap();
    let autoload = home.path().join("data/nushell/vendor/autoload");
    let (nu_root, _nu) = nu_answering(&autoload, "");

    let warnings = integrate(
        Path::new(SH_LOGIN),
        nu_root.path().as_os_str(),
        home.path(),
        &Exported::default(),
        Duration::from_secs(5),
    )
    .unwrap();

    assert_eq!(warnings, vec![]);
    assert_eq!(
        std::fs::read_to_string(autoload.join("fadogen.nu")).unwrap(),
        format!("{GENERATED_HEADER}\n{}\n", nu_line(&shims))
    );
}

#[test]
fn nushell_on_the_path_without_an_answer_gets_a_warning_and_no_file() {
    let shims = shims();
    let home = TempDir::new().unwrap();
    let autoload = home.path().join("autoload");
    let config = if cfg!(target_os = "macos") {
        home.path().join("Library/Application Support")
    } else {
        home.path().join(".config")
    };

    for before in ["exit 1", "sleep 3"] {
        let (nu_root, _nu) = nu_answering(&autoload, before);

        let warnings = integrate(
            Path::new(SH_LOGIN),
            nu_root.path().as_os_str(),
            home.path(),
            &Exported::default(),
            Duration::from_millis(300),
        )
        .unwrap();

        assert_eq!(
            warnings,
            vec![ShellWarning {
                path: Some(config.join("nushell/config.nu")),
                line: nu_line(&shims),
                reason: ShellWarningReason::NuUnanswered,
            }],
            "{before}"
        );
        assert!(!autoload.exists(), "{before}");
        assert!(!config.exists(), "{before}");
    }
}

/// fish as the login shell, and on the PATH as well, the usual case,
/// is integrated once: one file, one warning at most.
#[test]
fn a_fish_login_shell_on_the_path_is_integrated_once() {
    use std::os::unix::fs::PermissionsExt;
    let shims = shims();
    let (fish_bin, path) = path_with_fish();
    let fish = fish_bin.path().join("fish");
    let home = TempDir::new().unwrap();
    let read_only = TempDir::new().unwrap();
    let read_only_conf_d = read_only.path().join(".config/fish/conf.d");
    std::fs::create_dir_all(&read_only_conf_d).unwrap();
    std::fs::set_permissions(&read_only_conf_d, std::fs::Permissions::from_mode(0o555)).unwrap();

    let warnings = integrate(
        &fish,
        &path,
        home.path(),
        &Exported::default(),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(warnings, vec![]);
    let conf_d = home.path().join(".config/fish/conf.d");
    assert_eq!(std::fs::read_dir(&conf_d).unwrap().count(), 1);
    assert_eq!(
        std::fs::read_to_string(conf_d.join("fadogen.fish")).unwrap(),
        format!("{GENERATED_HEADER}\n{}\n", fish_line(&shims))
    );

    if !permissions_refuse_writes() {
        return;
    }
    let unwritable = integrate(
        &fish,
        &path,
        read_only.path(),
        &Exported::default(),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(unwritable.len(), 1, "{unwritable:?}");
    assert!(matches!(
        unwritable[0].reason,
        ShellWarningReason::Unwritable { .. }
    ));
}

#[test]
fn a_nushell_login_shell_on_the_path_is_warned_about_once() {
    let shims = shims();
    let home = TempDir::new().unwrap();
    let (nu_root, nu) = nu_answering(&home.path().join("autoload"), "exit 1");

    let warnings = integrate(
        &nu,
        nu_root.path().as_os_str(),
        home.path(),
        &Exported::default(),
        Duration::from_secs(5),
    )
    .unwrap();

    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].reason, ShellWarningReason::NuUnanswered);
    assert_eq!(warnings[0].line, nu_line(&shims));
}

#[test]
fn fish_on_the_path_is_integrated_besides_an_uncovered_login_shell() {
    let shims = shims();
    let home = TempDir::new().unwrap();
    let (_bin, path) = path_with_fish();

    let warnings = integrate(
        Path::new("/usr/local/bin/tcsh"),
        &path,
        home.path(),
        &Exported::default(),
        Duration::from_secs(5),
    )
    .unwrap();

    assert_eq!(
        warnings,
        vec![ShellWarning {
            path: Some(home.path().join(".tcshrc")),
            line: format!("set path = ( '{}' $path:q )", shims.display()),
            reason: ShellWarningReason::UncoveredShell {
                shell: "tcsh".into()
            },
        }]
    );
    assert!(
        home.path()
            .join(".config/fish/conf.d/fadogen.fish")
            .exists()
    );
}

/// An exported `XDG_CONFIG_HOME` takes fish's snippet there, whatever
/// the environment the integration itself runs in.
#[test]
fn fish_follows_the_exported_xdg_config_home() {
    let shims = shims();
    let home = TempDir::new().unwrap();
    let xdg = TempDir::new().unwrap();
    let (_bin, path) = path_with_fish();

    let warnings = integrate(
        Path::new(SH_LOGIN),
        &path,
        home.path(),
        &Exported {
            xdg_config_home: Some(xdg.path().into()),
            ..Exported::default()
        },
        Duration::from_secs(5),
    )
    .unwrap();

    assert_eq!(warnings, vec![]);
    assert_eq!(
        std::fs::read_to_string(xdg.path().join("fish/conf.d/fadogen.fish")).unwrap(),
        format!("{GENERATED_HEADER}\n{}\n", fish_line(&shims))
    );
    assert!(!home.path().join(".config").exists());
}
