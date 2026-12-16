use crate::infra::podman::CommandOutput;
use std::time::Duration;

pub(super) async fn wait_for_pong(
    mut ping: impl AsyncFnMut() -> CommandOutput,
) -> Result<(), CommandOutput> {
    let mut attempts = 0;
    loop {
        attempts += 1;
        let output = ping().await;
        if output.success() && output.stdout.trim() == "PONG" {
            return Ok(());
        }
        if attempts == 60 {
            return Err(output);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_refused_connection_during_startup_is_retried() {
    let mut replies = [
        CommandOutput {
            code: Some(1),
            stdout: String::new(),
            stderr: "Connection refused".into(),
        },
        CommandOutput {
            code: Some(0),
            stdout: "PONG\n".into(),
            stderr: String::new(),
        },
    ]
    .into_iter();
    wait_for_pong(async || replies.next().unwrap())
        .await
        .unwrap();
    assert_eq!(replies.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn persistent_failure_returns_the_last_probe_for_diagnosis() {
    let mut attempts = 0;
    let last = wait_for_pong(async || {
        attempts += 1;
        CommandOutput {
            code: Some(1),
            stdout: "PONG".into(),
            stderr: format!("failure {attempts}"),
        }
    })
    .await
    .unwrap_err();
    assert_eq!(last.stderr, "failure 60");
}
