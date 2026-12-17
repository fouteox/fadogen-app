use super::*;

/// Configures nushell found at `nu` for `home`, asking it within
/// `timeout`.
fn install_for_nu(nu: &Path, home: &Path, timeout: Duration) -> Vec<ShellWarning> {
    let dirs = ShellDirs::from_env(
        &Shell::Nu,
        nu,
        home.to_path_buf(),
        &Exported::default(),
        timeout,
    );
    install_for(&Shell::Nu, &dirs).unwrap()
}

#[test]
fn nushell_loads_a_file_from_the_directory_nu_names() {
    let shims = shims();
    let home = TempDir::new().unwrap();
    let autoload = home.path().join("data/nushell/vendor/autoload");
    let (_root, nu) = nu_answering(&autoload, "echo 'profile noise'");

    let warnings = install_for_nu(&nu, home.path(), Duration::from_secs(5));

    assert_eq!(warnings, vec![]);
    let script = std::fs::read_to_string(autoload.join("fadogen.nu")).unwrap();
    assert!(
        script.contains(&format!(
            "use std/util \"path add\"; path add '{}'",
            shims.display()
        )),
        "{script}"
    );
}

/// A read-only directory keeps the generated file out: the user
/// gets its line rather than a PATH left as it was in silence.
#[test]
fn an_unwritable_generated_file_comes_back_as_a_warning() {
    use std::os::unix::fs::PermissionsExt;
    if !permissions_refuse_writes() {
        return;
    }
    let shims = shims();
    let home = TempDir::new().unwrap();
    let conf_d = home.path().join(".config/fish/conf.d");
    let autoload = home.path().join("autoload");
    for dir in [&conf_d, &autoload] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    }
    let (_root, nu) = nu_answering(&autoload, "");

    let fish = install_for(&Shell::Fish, &dirs(home.path())).unwrap();
    let nushell = install_for_nu(&nu, home.path(), Duration::from_secs(5));

    for (warnings, path, line) in [
        (
            fish,
            conf_d.join("fadogen.fish"),
            format!("fish_add_path --global --move --path '{}'", shims.display()),
        ),
        (nushell, autoload.join("fadogen.nu"), nu_line(&shims)),
    ] {
        assert_eq!(warnings.len(), 1, "{}", path.display());
        assert_eq!(warnings[0].path.as_ref(), Some(&path));
        assert_eq!(warnings[0].line, line);
        assert!(matches!(
            warnings[0].reason,
            ShellWarningReason::Unwritable { .. }
        ));
    }
}

/// Without an answer from `nu`, no directory is guessed: the user
/// gets the line for `config.nu`.
#[test]
fn nushell_without_an_answer_gets_a_warning_and_no_file() {
    let shims = shims();
    let home = TempDir::new().unwrap();
    let autoload = home.path().join("autoload");
    let (_failing_root, failing) = nu_answering(&autoload, "exit 1");
    let (_slow_root, slow) = nu_answering(&autoload, "sleep 3");
    let config = if cfg!(target_os = "macos") {
        home.path().join("Library/Application Support")
    } else {
        home.path().join(".config")
    };

    for nu in [failing, slow, home.path().join("missing-nu")] {
        let warnings = install_for_nu(&nu, home.path(), Duration::from_millis(300));

        assert_eq!(
            warnings,
            vec![ShellWarning {
                path: Some(config.join("nushell/config.nu")),
                line: format!("use std/util \"path add\"; path add '{}'", shims.display()),
                reason: ShellWarningReason::NuUnanswered,
            }],
            "{}",
            nu.display()
        );
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
    }
}
