use super::{LAUNCHER, Script, frame, run_with_login_shell};

/// Values a shell would read as code anywhere but inside a variable.
const HOSTILE: &[&str] = &[
    "'",
    "\"",
    "$HOME",
    "`touch WITNESS`",
    "\\",
    "\\'",
    "line\nbreak",
    "$(touch WITNESS)",
    "; touch WITNESS",
    "",
    " spaced ",
    "*",
    "-n",
    "}",
    "{",
    "été 東京 🦀",
    "it's \"$(touch WITNESS)\" `touch WITNESS` ${HOME} \\'",
];

/// The login shells installed here among those a server may give its
/// accounts.
fn login_shells() -> Vec<&'static str> {
    ["sh", "dash", "bash", "zsh", "fish", "ksh", "mksh"]
        .into_iter()
        .filter(|shell| {
            std::process::Command::new("sh")
                .args(["-c", "command -v \"$1\" >/dev/null", "sh", shell])
                .status()
                .is_ok_and(|status| status.success())
        })
        .collect()
}

#[test]
fn the_launcher_carries_no_character_a_login_shell_reads_in_single_quotes() {
    let quoted = LAUNCHER
        .strip_prefix("/bin/sh -c '")
        .and_then(|rest| rest.strip_suffix('\''))
        .expect("one single-quoted program");
    assert!(!quoted.contains('\''));
    assert!(!quoted.contains('\\'));
    assert!(!quoted.contains('\n'));
}

#[test]
fn hostile_values_reach_the_script_intact_under_every_login_shell() {
    let shells = login_shells();
    assert!(shells.contains(&"sh"));
    for shell in shells {
        let cwd = tempfile::tempdir().unwrap();
        let mut script = Script::new();
        for value in HOSTILE {
            script.arg(value).unwrap();
        }
        script.var("VALUE", HOSTILE[HOSTILE.len() - 1]).unwrap();
        script.line("for value do printf '[%s]' \"$value\"; done");
        script.line("printf '<%s>' \"$VALUE\"");
        let output = run_with_login_shell(shell, &script, b"", |command| {
            command.current_dir(cwd.path());
        });
        assert!(
            output.status.success(),
            "{shell}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected: String = HOSTILE.iter().map(|value| format!("[{value}]")).collect();
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("{expected}<{}>", HOSTILE[HOSTILE.len() - 1]),
            "{shell}"
        );
        assert!(!cwd.path().join("WITNESS").exists(), "{shell} ran a value");
    }
}

#[test]
fn the_input_after_the_script_is_the_script_s_standard_input() {
    let input: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let output = run_with_login_shell("sh", &Script::from_code("exec cat"), &input, |_| {});
    assert!(output.status.success());
    assert_eq!(output.stdout, input);
}

#[test]
fn a_command_that_reads_standard_input_never_swallows_the_script() {
    let output = run_with_login_shell("sh", &Script::from_code("cat\necho after"), b"", |_| {});
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "after\n");
}

#[test]
fn the_exit_code_of_the_script_is_the_exit_code_of_the_command() {
    let output = run_with_login_shell("sh", &Script::from_code("exit 7"), b"", |_| {});
    assert_eq!(output.status.code(), Some(7));
}

/// A transfer cut anywhere before its end runs no line of the script.
#[test]
fn a_script_cut_short_runs_nothing() {
    use std::io::Write;
    let cwd = tempfile::tempdir().unwrap();
    let mut script = Script::new();
    script.var("VALUE", "{ } ; '").unwrap();
    script.line("touch WITNESS");
    script.line("show() { printf '%s' \"$VALUE\"; }");
    script.line("show");
    let framed = frame(&script);
    let header = framed.iter().position(|&byte| byte == b'\n').unwrap() + 1;
    for cut in header..framed.len() - 1 {
        let mut child = std::process::Command::new("sh")
            .arg("-c")
            .arg(LAUNCHER)
            .current_dir(cwd.path())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(&framed[..cut]).unwrap();
        drop(stdin);
        assert!(!child.wait().unwrap().success(), "cut at {cut}");
        assert!(
            !cwd.path().join("WITNESS").exists(),
            "cut at {cut} ran a line"
        );
    }
}
