//! SSH publication adapter; values travel on stdin, never in argv or files.
use super::SecretPublication;
use crate::domain::servers::provisioning::transfer;
use crate::domain::servers::{
    deployment::service,
    error::{Result, ServerError},
};
use crate::domain::teams::model::Server;
use crate::infra::ssh::{CommandOutput, SshClient};
use crate::shared::shell::Script;
use sqlx::SqlitePool;
use std::time::Duration;

/// Bound on opening the SSH connection.
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(30);

/// Bound on reading the server's clock, uploading the publisher script and opening the
/// channel that runs it.
const PREPARATION_TIMEOUT: Duration = Duration::from_secs(20);

/// Time the server gives the publication, counted on its uptime from the reading taken during
/// preparation. Past it the publisher's supervisor no longer starts the publication, and
/// kills its whole process group.
const PUBLISHER_BUDGET: Duration = Duration::from_secs(400);

/// How long the local wait outlasts [`PUBLISHER_BUDGET`]. The supervisor gives the processes
/// it kills at the deadline its `KILL_GRACE` to exit, and the ten seconds beyond that cover a
/// process that still finishes a system call and a server clock running slower than the
/// local one.
const CLOCK_MARGIN: Duration = Duration::from_secs(15);

/// Bound on removing the uploaded script, attempted whatever the outcome.
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(10);

/// Exit code of a supervisor whose publication succeeded and left no process behind.
const PUBLISHED: i32 = 0;

/// Exit code of a supervisor whose publication failed or never started, and left no process
/// behind. Any exit code other than this one and [`PUBLISHED`] leaves that unknown.
const SETTLED: i32 = 3;

// The caller holds the team's publication lease until [`publish`] returns, and incident
// declarations and member removals on this device wait for that lease, so a whole
// publication ends within eight minutes.
const _: () = assert!(
    CONNECTION_TIMEOUT.as_secs()
        + PREPARATION_TIMEOUT.as_secs()
        + PUBLISHER_BUDGET.as_secs()
        + CLOCK_MARGIN.as_secs()
        + CLEANUP_TIMEOUT.as_secs()
        <= 8 * 60
);

pub async fn publish(
    pool: &SqlitePool,
    server: &Server,
    publication: &SecretPublication,
) -> Result<String> {
    let ssh = within(CONNECTION_TIMEOUT, service::connect(pool, server)).await?;
    publish_over_ssh(&ssh, publication).await
}

/// Runs a step before the publisher under `deadline`, reporting an expired one as a failed
/// publication. Such a step never starts the publisher, so dropping it leaves nothing on the
/// server that could create a secret.
async fn within<T>(
    deadline: Duration,
    step: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::time::timeout(deadline, step)
        .await
        .map_err(|_| publication_error())?
}

/// The server's boot and its uptime in whole seconds, as read during preparation.
#[derive(Debug, PartialEq)]
struct ServerClock {
    boot_id: String,
    uptime_secs: u64,
}

/// Parses what `cat /proc/sys/kernel/random/boot_id /proc/uptime` prints, or returns `None`
/// when the output has another shape.
fn parse_server_clock(stdout: &str) -> Option<ServerClock> {
    let mut lines = stdout.lines();
    let boot_id = lines.next()?;
    let (seconds, _) = lines.next()?.split_once('.')?;
    if boot_id.len() != 36 || !boot_id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return None;
    }
    Some(ServerClock {
        boot_id: boot_id.to_string(),
        uptime_secs: seconds.parse().ok()?,
    })
}

pub(super) async fn publish_over_ssh(
    ssh: &SshClient,
    publication: &SecretPublication,
) -> Result<String> {
    // Each invocation carries its own runtime, avoiding replacement under an
    // already authenticated concurrent publisher. These files contain code only.
    let runtime =
        serde_json::to_string(include_str!("../runtime.py")).map_err(|_| publication_error())?;
    let script = format!(
        "import sys, types\nruntime = types.ModuleType('fadogen_deployment_runtime')\nexec({runtime}, runtime.__dict__)\nsys.modules[runtime.__name__] = runtime\n{}",
        include_str!("../secret_publish.py")
    );
    let input = serde_json::to_vec(publication).map_err(|_| publication_error())?;
    let path = format!(
        ".local/bin/fadogen-secret-publish-{}.py",
        uuid::Uuid::new_v4()
    );
    let prepared = within(PREPARATION_TIMEOUT, async {
        let reading = ssh
            .exec(&Script::from_code("test -d .local/bin && test -d .config/fadogen && cat /proc/sys/kernel/random/boot_id /proc/uptime"))
            .await?;
        let read_at = tokio::time::Instant::now();
        if !reading.success() {
            return Err(publication_error());
        }
        let clock = parse_server_clock(&reading.stdout).ok_or_else(publication_error)?;
        ssh.upload(&path, script.as_bytes()).await?;
        // A channel that cannot open fails here, before the publisher could start.
        let channel = ssh.open_session().await?;
        Ok((clock, read_at, channel))
    })
    .await;
    let result = match prepared {
        Ok((clock, read_at, channel)) => {
            // The server read its clock before this device received the reading, so the
            // server's deadline passes before this one.
            let deadline = read_at + PUBLISHER_BUDGET + CLOCK_MARGIN;
            run_publisher(deadline, async {
                Ok(channel
                    .exec_with_stdin(&publisher_script(&path, &clock)?, &input)
                    .await?)
            })
            .await
        }
        Err(e) => Err(e),
    };
    // A preparation past its deadline may already have uploaded the script.
    if let Ok(remove) = transfer::remove_file(&path) {
        let _ = tokio::time::timeout(CLEANUP_TIMEOUT, ssh.exec(&remove)).await;
    }
    let output = result?;
    let expected = format!(
        "fadogen-{}-app-secret-{}",
        publication.site_id, publication.id
    );
    // Never forward remote diagnostics: inspect --showsecret can contain values.
    if !output.success() || output.stdout.trim() != expected {
        return Err(publication_error());
    }
    Ok(expected)
}

/// Waits for the publisher until `deadline`, by which the server has killed it. Only an exit
/// with [`PUBLISHED`] or [`SETTLED`] shows that no process of the publication remains. After
/// any other exit, or a transport failure, one may still run on the server, so this keeps
/// waiting until `deadline` before returning that outcome.
async fn run_publisher(
    deadline: tokio::time::Instant,
    run: impl std::future::Future<Output = Result<CommandOutput>>,
) -> Result<CommandOutput> {
    match tokio::time::timeout_at(deadline, run).await {
        Ok(Ok(output)) if matches!(output.exit_code, PUBLISHED | SETTLED) => Ok(output),
        Ok(outcome) => {
            tokio::time::sleep_until(deadline).await;
            outcome
        }
        Err(_) => Err(publication_error()),
    }
}

/// The script that runs the uploaded publisher at `path` as the supervisor of its own
/// publication, which it starts only on the boot `clock` was read on and while
/// [`PUBLISHER_BUDGET`] has not passed on the server's uptime since that reading. The
/// publisher replaces the shell and reads the request on the standard input it inherits.
fn publisher_script(path: &str, clock: &ServerClock) -> Result<Script> {
    let mut script = Script::new();
    script
        .var("PUBLISHER", path)?
        .var("BOOT_ID", &clock.boot_id)?
        .var(
            "DEADLINE",
            (clock.uptime_secs + PUBLISHER_BUDGET.as_secs()).to_string(),
        )?;
    script.line("exec python3 \"$PUBLISHER\" \"$BOOT_ID\" \"$DEADLINE\"");
    Ok(script)
}

fn publication_error() -> ServerError {
    ServerError::Validation(
        "Site secret publication failed; existing secrets were preserved".into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOT: &str = "3f2f0c6e-7b2d-4b54-9a8e-1d9f8b7c6a5e";

    fn exited(exit_code: i32) -> CommandOutput {
        CommandOutput {
            exit_code,
            stdout: String::new(),
            stderr: String::new(),
        }
    }

    #[tokio::test]
    async fn a_step_before_the_publisher_fails_at_its_deadline() {
        let error = within(
            Duration::from_millis(50),
            std::future::pending::<Result<String>>(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), publication_error().to_string());
    }

    #[tokio::test(start_paused = true)]
    async fn a_publisher_that_fails_early_keeps_the_lease_until_its_deadline() {
        let deadline = tokio::time::Instant::now() + PUBLISHER_BUDGET;
        let failed = run_publisher(deadline, async { Err(publication_error()) }).await;
        assert!(failed.is_err());
        // A dropped connection may leave the publisher running on the server until the server
        // kills it, so the caller keeps its lease until then.
        assert!(tokio::time::Instant::now() >= deadline);
    }

    #[tokio::test(start_paused = true)]
    async fn a_confirmed_exit_releases_the_lease_at_once() {
        for exit_code in [PUBLISHED, SETTLED] {
            let started = tokio::time::Instant::now();
            let returned =
                run_publisher(started + PUBLISHER_BUDGET, async { Ok(exited(exit_code)) }).await;
            assert_eq!(returned.unwrap().exit_code, exit_code);
            assert_eq!(started.elapsed(), Duration::ZERO);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_unconfirmed_exit_keeps_the_lease_until_its_deadline() {
        for exit_code in [1, 137] {
            let deadline = tokio::time::Instant::now() + PUBLISHER_BUDGET;
            let returned = run_publisher(deadline, async { Ok(exited(exit_code)) }).await;
            assert_eq!(returned.unwrap().exit_code, exit_code);
            // A supervisor that crashed, or was killed from outside, may leave the publisher
            // running on the server.
            assert!(tokio::time::Instant::now() >= deadline);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_publisher_that_never_ends_fails_at_its_deadline() {
        let deadline = tokio::time::Instant::now() + PUBLISHER_BUDGET;
        let error = run_publisher(deadline, std::future::pending::<Result<CommandOutput>>())
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), publication_error().to_string());
        assert!(tokio::time::Instant::now() >= deadline);
    }

    #[test]
    fn the_server_clock_reading_gives_its_boot_and_whole_seconds_of_uptime() {
        assert_eq!(
            parse_server_clock(&format!("{BOOT}\n12345.67 45678.90\n")),
            Some(ServerClock {
                boot_id: BOOT.into(),
                uptime_secs: 12345,
            })
        );
        assert_eq!(parse_server_clock("not a boot id\n12.00 3.00\n"), None);
        assert_eq!(parse_server_clock(&format!("{BOOT}\n")), None);
        // The boot id goes into the publisher command, so only a UUID shape is accepted.
        assert_eq!(
            parse_server_clock("3f2f0c6e-7b2d-4b54-9a8e-1d9f8b7c6a5'\n1.00 2.00\n"),
            None
        );
    }

    /// The publisher gets the boot and its deadline as its arguments, and the
    /// request, which follows the script on the channel, as its standard input:
    /// a fake `python3` prints both.
    #[cfg(unix)]
    #[test]
    fn the_supervisor_gets_the_read_boot_and_its_deadline() {
        let bin = tempfile::tempdir().unwrap();
        crate::shared::test_exec::write_executable(
            &bin.path().join("python3"),
            "#!/bin/sh\nfor a do printf '[%s]' \"$a\"; done\ncat\n",
            0o700,
        );
        let clock = ServerClock {
            boot_id: BOOT.into(),
            uptime_secs: 1000,
        };
        let path = ".local/bin/it's $(id).py";
        let request = b"{\"value\": \"it's $(id)\"}\n";
        let output = crate::infra::ssh::run_like_a_server(
            &publisher_script(path, &clock).unwrap(),
            request,
            |command| {
                command.env("PATH", format!("{}:/usr/bin:/bin", bin.path().display()));
            },
        );
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("[{path}][{BOOT}][1400]{{\"value\": \"it's $(id)\"}}\n")
        );
    }

    #[test]
    fn the_settled_exit_code_matches_the_supervisor() {
        let publisher = include_str!("../secret_publish.py");
        assert!(publisher.contains(&format!("\nSETTLED = {SETTLED}\n")));
    }

    #[test]
    fn the_local_margin_outlasts_the_supervisor_grace_by_ten_seconds() {
        let grace: u64 = include_str!("../secret_publish.py")
            .lines()
            .find_map(|line| line.strip_prefix("KILL_GRACE = "))
            .and_then(|value| value.parse().ok())
            .expect("the supervisor declares its kill grace");
        assert!(CLOCK_MARGIN.as_secs() >= grace + 10);
    }
}
