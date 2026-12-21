use super::*;

/// Each uncovered shell is told its usual startup file and a line in
/// its own syntax, and nothing is written for it.
#[test]
fn an_uncovered_shell_gets_a_warning_and_no_file() {
    let shims = shims().display().to_string();
    let temp = TempDir::new().unwrap();
    let home = temp.path();
    let config = home.join(".config");
    let cases = [
        (
            "tcsh",
            Some(home.join(".tcshrc")),
            format!("set path = ( '{shims}' $path:q )"),
        ),
        (
            "pwsh",
            Some(config.join("powershell/profile.ps1")),
            format!("$env:PATH = '{shims}' + [IO.Path]::PathSeparator + $env:PATH"),
        ),
        (
            "xonsh",
            Some(config.join("xonsh/rc.xsh")),
            format!("$PATH.insert(0, '{shims}')"),
        ),
        (
            "elvish",
            Some(config.join("elvish/rc.elv")),
            format!("set paths = ['{shims}' $@paths]"),
        ),
        ("bashful", None, shims.clone()),
    ];

    for (name, path, line) in cases {
        let warnings = install_for(&Shell::Uncovered(name.into()), &dirs(home)).unwrap();

        assert_eq!(
            warnings,
            vec![ShellWarning {
                path,
                line,
                reason: ShellWarningReason::UncoveredShell { shell: name.into() },
            }],
            "{name}"
        );
        assert_eq!(std::fs::read_dir(home).unwrap().count(), 0, "{name}");
    }
}

/// csh reads `.cshrc` only, and tcsh reads it when `.tcshrc` is
/// missing: a new `.tcshrc` would hide it.
#[test]
fn tcsh_is_pointed_to_an_existing_cshrc() {
    let shims = shims();
    let temp = TempDir::new().unwrap();
    let home = temp.path();
    std::fs::write(home.join(".cshrc"), "").unwrap();

    for name in ["tcsh", "csh"] {
        let warnings = install_for(&Shell::Uncovered(name.into()), &dirs(home)).unwrap();
        assert_eq!(warnings[0].path, Some(home.join(".cshrc")), "{name}");
        assert_eq!(
            warnings[0].line,
            format!("set path = ( '{}' $path:q )", shims.display()),
            "{name}"
        );
    }
}
