//! Writing fake executables for tests without racing `ETXTBSY`.
//!
//! Linux refuses to exec a file while any process holds it open for writing.
//! A test that writes a script in-process leaves that write descriptor open for
//! a moment, and a `fork` from another test thread in that window copies it
//! into a child that keeps it until its own `exec`. Running the script then
//! fails with "Text file busy". Writing the file from a short-lived child
//! process instead means this process never holds the descriptor, so no
//! sibling fork can inherit it, and it is closed once the child exits.
//!
//! Windows has neither the race nor a mode bit: the file is written in place,
//! and the `sh` of Git for Windows runs it as a script from its `#!` line.

use std::path::Path;

/// Writes `body` to `path` with the given permission `mode`, from a child
/// process on Unix and in place on Windows, which ignores `mode`.
#[cfg(not(unix))]
pub(crate) fn write_executable(path: &Path, body: &str, _mode: u32) {
    std::fs::write(path, body)
        .unwrap_or_else(|error| panic!("writing {} failed: {error}", path.display()));
}

/// Writes `body` to `path` with the given permission `mode`, from a child
/// process on Unix and in place on Windows, which ignores `mode`.
#[cfg(unix)]
pub(crate) fn write_executable(path: &Path, body: &str, mode: u32) {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg("cat > \"$1\" && chmod \"$2\" \"$1\"")
        .arg("sh")
        .arg(path)
        .arg(format!("{mode:o}"))
        .stdin(Stdio::piped())
        .spawn()
        .expect("spawn the writer of a test executable");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(body.as_bytes())
        .expect("send the test executable body");
    let status = child
        .wait()
        .expect("wait for the writer of a test executable");
    assert!(
        status.success(),
        "writing {} failed: {status}",
        path.display()
    );
}

/// Runs the calling test alone in a child of this test binary, with the
/// environment `configure` gives it: `false` in the parent, once the child has
/// passed, `true` in the child, which then runs the body. For a test that must
/// own its `PATH` or its `HOME`.
#[cfg(target_os = "linux")]
pub(crate) fn is_isolated_child(configure: impl FnOnce(&mut std::process::Command)) -> bool {
    const MARK: &str = "FADOGEN_ISOLATED_TEST";
    if std::env::var_os(MARK).is_some() {
        return true;
    }
    let thread = std::thread::current();
    let name = thread
        .name()
        .expect("a test thread carries its test's name");
    let mut child =
        std::process::Command::new(std::env::current_exe().expect("the path of the test binary"));
    child.args(["--exact", name, "--nocapture"]).env(MARK, "1");
    configure(&mut child);
    let output = child.output().expect("run the isolated test");
    assert!(
        output.status.success(),
        "{name}, isolated, failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}
