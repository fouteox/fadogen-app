//! Podman transport for the isolated cache and database copy benches.

use std::process::Stdio;

use tokio::io::AsyncWriteExt;

use crate::infra::podman::{CommandOutput, Machine, PodmanPort};
use crate::shared::event_emitter::EventEmitter;
use crate::shared::shell::{Script, shell_quote};

/// The start timeout a project member's Unit writes, as a copy into the
/// container is handed it.
pub(super) const MEMBER_START_TIMEOUT: Option<std::time::Duration> =
    Some(std::time::Duration::from_secs(90));

/// The two servers and the network that joins them, removed whatever
/// the test does.
pub(super) struct CopyBench {
    /// The member of the project's pod, where every client runs.
    pub(super) member: String,
    /// The passwordless stand-in for the native database or cache.
    pub(super) native: String,
    pub(super) network: String,
}

impl CopyBench {
    pub(super) fn start(member: String, suffix: &str, network: String) -> Self {
        let created = std::process::Command::new("podman")
            .args(["network", "create", &network])
            .output()
            .expect("create isolated copy network");
        assert!(
            created.status.success(),
            "cannot create {network}: {}",
            String::from_utf8_lossy(&created.stderr)
        );
        Self {
            member,
            native: format!("fadogen-native-{suffix}"),
            network,
        }
    }
}

impl Drop for CopyBench {
    fn drop(&mut self) {
        for name in [&self.member, &self.native] {
            let _ = std::process::Command::new("podman")
                .args(["rm", "--force", "--volumes", name])
                .output();
        }
        let _ = std::process::Command::new("podman")
            .args(["network", "rm", "--force", &self.network])
            .output();
    }
}

/// Only the member is ever executed in, which is the copy's own rule;
/// `is-active` answers for a container that really is running.
impl PodmanPort for CopyBench {
    fn channel(&self) -> crate::infra::podman::Channel {
        crate::infra::podman::Channel::Machine
    }
    async fn client_version(&self) -> crate::infra::podman::Result<Option<String>> {
        unreachable!()
    }
    async fn wsl_status(
        &self,
    ) -> crate::infra::podman::Result<Option<crate::infra::podman::WslStatus>> {
        unreachable!()
    }
    async fn user_systemd(
        &self,
    ) -> crate::infra::podman::Result<Option<crate::infra::podman::UserSystemd>> {
        unreachable!()
    }
    async fn default_machine_user_mode_networking(
        &self,
    ) -> crate::infra::podman::Result<Option<bool>> {
        unreachable!()
    }
    async fn list_machines(&self) -> crate::infra::podman::Result<Vec<Machine>> {
        unreachable!()
    }
    async fn init_default_machine(&self) -> crate::infra::podman::Result<()> {
        unreachable!()
    }
    async fn start_default_machine(&self) -> crate::infra::podman::Result<()> {
        unreachable!()
    }
    async fn stop_default_machine(&self) -> crate::infra::podman::Result<()> {
        unreachable!()
    }
    async fn ssh(
        &self,
        command: &[&str],
        _: Option<&Script>,
    ) -> crate::infra::podman::Result<CommandOutput> {
        assert_eq!(
            command,
            [
                "systemctl",
                "--user",
                "is-active",
                &format!("{}.service", self.member)
            ],
            "the copy drives nothing else outside the member"
        );
        Ok(CommandOutput {
            code: Some(0),
            stdout: "active\n".into(),
            stderr: String::new(),
        })
    }
    async fn exec_script(
        &self,
        container: &str,
        script: &Script,
    ) -> crate::infra::podman::Result<CommandOutput> {
        assert_eq!(
            container,
            shell_quote(&self.member),
            "copy targeted a different container"
        );
        Ok(exec_in(&self.member, script).await)
    }
}

pub(super) async fn exec_in(container: &str, script: &Script) -> CommandOutput {
    let mut child = tokio::process::Command::new("podman")
        .args(["exec", "-i", container, "sh", "-s"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("podman exec");
    let mut input = child.stdin.take().expect("stdin");
    input
        .write_all(&script.render())
        .await
        .expect("write stdin");
    input.shutdown().await.expect("close stdin");
    drop(input);
    child.wait_with_output().await.expect("exec output").into()
}

pub(super) fn silent_emitter() -> EventEmitter {
    std::sync::Arc::new(|_: &str, _: serde_json::Value| {})
}
