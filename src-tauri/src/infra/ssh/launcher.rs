use super::Script;
#[cfg(all(test, unix))]
use std::process::Stdio;

/// The one command every [`Script`] asks the server to run.
///
/// The account's login shell reads it first, and that shell may be bash,
/// zsh, fish or another: the text holds no value, and neither `'` nor `\`,
/// the only characters any of them reads inside single quotes, so each
/// hands `/bin/sh` the same program. That program reads the script from
/// standard input, framed by [`frame`]: its length in bytes on one line,
/// which `read` takes byte by byte, then exactly that many bytes, which
/// `dd` takes one at a time so nothing past the script is consumed. Only
/// once the whole script is held does `eval` run it, so whatever follows
/// on standard input is the script's own, and a command it runs that reads
/// standard input never swallows the rest of the script.
pub(super) const LAUNCHER: &str = "/bin/sh -c 'IFS= read -r fadogen_length && fadogen_script=$(dd bs=1 count=\"$fadogen_length\" 2>/dev/null) && [ -n \"$fadogen_script\" ] && eval \"$fadogen_script\"'";

/// What [`LAUNCHER`] reads ahead of the script's own input: the rendered
/// script inside one `{ }` group, preceded by the group's length. A
/// transfer cut short leaves the group open, a syntax error for `eval`, or
/// brings nothing, which the launcher refuses, so a partial script never
/// runs any of its lines and never passes for a success.
pub(super) fn frame(script: &Script) -> Vec<u8> {
    let mut program = b"{\n".to_vec();
    program.extend_from_slice(&script.render());
    program.extend_from_slice(b"}\n");
    let mut framed = format!("{}\n", program.len()).into_bytes();
    framed.extend_from_slice(&program);
    framed
}

/// Runs `script` the way a server runs it: a login shell, `sh` here, reads
/// [`LAUNCHER`] as its command and gets the [`frame`] of `script`, then
/// `input`, on its standard input. `configure` sets the directory and the
/// environment the server would give it.
#[cfg(all(test, unix))]
pub(crate) fn run_like_a_server(
    script: &Script,
    input: &[u8],
    configure: impl FnOnce(&mut std::process::Command),
) -> std::process::Output {
    run_with_login_shell("sh", script, input, configure)
}

#[cfg(all(test, unix))]
fn run_with_login_shell(
    login_shell: &str,
    script: &Script,
    input: &[u8],
    configure: impl FnOnce(&mut std::process::Command),
) -> std::process::Output {
    use std::io::Write;
    let mut command = std::process::Command::new(login_shell);
    command
        .arg("-c")
        .arg(LAUNCHER)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure(&mut command);
    let mut child = command.spawn().expect("spawn the login shell");
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut bytes = frame(script);
    bytes.extend_from_slice(input);
    // Written from a thread, so that a script whose output fills its pipe
    // keeps draining. It may exit before it reads all of its input.
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&bytes);
    });
    let output = child.wait_with_output().expect("wait for the login shell");
    let _ = writer.join();
    output
}

/// What a server's shell does with [`LAUNCHER`] and a [`frame`]: run through
/// the login shells a server may have, cut short, or followed by input.
#[cfg(all(test, unix))]
mod launcher_tests;
