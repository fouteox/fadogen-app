use super::*;

/// An empty gzip stream, base64-encoded: the smallest thing a restore
/// can be handed that its own pipe reads to the end.
pub(super) const EMPTY_BACKUP: &str = "H4sIAAAAAAAAAwMAAAAAAAAAAAA=";

/// The clients of both engines, as fakes on a PATH of their own: each
/// writes the line it was called with to `calls`, the variables a
/// client reads from its environment first, then the ones that are
/// handed SQL give it back on standard output, so what the shell gives a
/// server comes back there, and the others only answer.
pub(super) struct FakeClients {
    dir: tempfile::TempDir,
}

impl FakeClients {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let log = dir.path().join("calls");
        // One write per call: both ends of a pipe log at once, and a
        // line written in pieces would interleave with the other's.
        let record = format!(
            "#!/bin/sh\nline=\"${{PGOPTIONS+PGOPTIONS=$PGOPTIONS }}${{PGDATABASE+PGDATABASE=$PGDATABASE }}${{MYSQL_PWD+MYSQL_PWD=$MYSQL_PWD }}${{0##*/}}\"\n\
                 for arg do line=\"$line $arg\"; done\nprintf '%s\\n' \"$line\" >> \"{}\"\n",
            log.display()
        );
        for program in ["psql", "mariadb", "mysql"] {
            crate::shared::test_exec::write_executable(
                &bin.join(program),
                &format!("{record}cat\n"),
                0o755,
            );
        }
        for program in [
            "pg_dump",
            "pg_isready",
            "mariadb-dump",
            "mariadb-admin",
            "mysqldump",
            "mysqladmin",
        ] {
            crate::shared::test_exec::write_executable(&bin.join(program), &record, 0o755);
        }
        Self { dir }
    }

    /// Has `program` run `body` in place of what it does by default.
    pub(super) fn replace(&self, program: &str, body: &str) {
        crate::shared::test_exec::write_executable(
            &self.dir.path().join("bin").join(program),
            &format!("#!/bin/sh\n{body}\n"),
            0o755,
        );
    }

    /// Runs `script`, as rendered, by a real shell from the fakes' own
    /// directory.
    pub(super) async fn run(&self, script: &str) -> std::process::Output {
        tokio::process::Command::new("sh")
            .arg("-c")
            .arg(script)
            .current_dir(self.dir.path())
            .env("PATH", self.path())
            .env_remove("PGOPTIONS")
            .env_remove("PGDATABASE")
            .env_remove("MYSQL_PWD")
            .output()
            .await
            .unwrap()
    }

    /// The fakes' directory ahead of the host's `PATH`, joined by the
    /// host's own separator: the `sh` of Git for Windows reads a
    /// Windows list.
    fn path(&self) -> std::ffi::OsString {
        let host = std::env::var_os("PATH").unwrap_or_default();
        std::env::join_paths(
            std::iter::once(self.dir.path().join("bin")).chain(std::env::split_paths(&host)),
        )
        .expect("the fakes' directory joins the host PATH")
    }

    /// Every call a client received, in order.
    pub(super) fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }
}

/// One phase run by a real shell against [`FakeClients`], its two
/// channels kept apart, with every call a client received. A phase that
/// does not run at all is a failure of its own: these scripts are
/// written for the `/bin/sh` of the images.
pub(super) async fn run_phase_with_calls(
    copy: &DataCopy<'_>,
    phase: Phase,
) -> (String, String, Vec<String>) {
    let script = engine_script(copy, phase, Some(EMPTY_BACKUP)).unwrap();
    let clients = FakeClients::new();
    let output = clients
        .run(&String::from_utf8(script.render()).unwrap())
        .await;
    assert!(
        output.status.success(),
        "{phase:?} did not run: {}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&script.render())
    );
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        clients.calls(),
    )
}

pub(super) async fn run_phase(copy: &DataCopy<'_>, phase: Phase) -> (String, String) {
    let (stdout, stderr, _) = run_phase_with_calls(copy, phase).await;
    (stdout, stderr)
}

/// The calls of one phase to `program`.
pub(super) async fn calls_to(copy: &DataCopy<'_>, phase: Phase, program: &str) -> Vec<String> {
    let (_, _, calls) = run_phase_with_calls(copy, phase).await;
    named(calls, program)
}

/// The calls among `calls` to `program`.
pub(super) fn named(calls: Vec<String>, program: &str) -> Vec<String> {
    calls
        .into_iter()
        .filter(|call| {
            call.split(' ')
                .find(|word| !word.contains('='))
                .is_some_and(|word| word == program)
        })
        .collect()
}

/// A script the port recorded, run against [`FakeClients`]: what it
/// handed the clients on standard output and error, and every call.
pub(super) async fn replayed(script: &str) -> (String, Vec<String>) {
    let clients = FakeClients::new();
    let output = clients.run(script).await;
    assert!(output.status.success(), "{output:?}\n{script}");
    (
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
        clients.calls(),
    )
}

/// What the target's clients were handed by one phase, on whichever
/// channel that phase leaves them speaking on: the backup's own phase
/// keeps standard output for the encoder alone.
pub(super) async fn handed_to_the_target(copy: &DataCopy<'_>, phase: Phase) -> String {
    let (stdout, stderr) = run_phase(copy, phase).await;
    format!("{stdout}{stderr}")
}
