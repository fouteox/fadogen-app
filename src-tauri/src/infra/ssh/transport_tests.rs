use super::{SshAuth, SshClient, SshConfig, generate_ed25519_keypair};
use crate::shared::shell::Script;
use std::time::Duration;
use tokio::net::TcpListener;

pub(crate) mod fixture;
use fixture::{Behavior, SftpFiles, start_server, start_server_pinned_host};

/// Fails the test rather than hang forever if a client operation never
/// completes (e.g. a malformed server response stalling the wait loop).
async fn within<T>(fut: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), fut)
        .await
        .expect("operation timed out")
}

fn password_config(port: u16, password: &str) -> SshConfig {
    SshConfig {
        host: "127.0.0.1".to_string(),
        port,
        username: "deploy".to_string(),
        auth: SshAuth::Password(password.to_string()),
        expected_host_key: None,
    }
}

fn key_config(port: u16, pem: &str) -> SshConfig {
    SshConfig {
        host: "127.0.0.1".to_string(),
        port,
        username: "admin".to_string(),
        auth: SshAuth::PrivateKey {
            pem: pem.to_string(),
            passphrase: None,
        },
        expected_host_key: None,
    }
}

fn random_password() -> String {
    getrandom::u64().expect("OS randomness").to_string()
}

struct PasswordServer {
    port: u16,
    password: String,
    fingerprint: String,
}

impl PasswordServer {
    async fn start(mut behavior: Behavior) -> Self {
        let password = random_password();
        behavior.accept_password = Some(password.clone());
        let (port, fingerprint) = start_server_pinned_host(behavior).await;
        Self {
            port,
            password,
            fingerprint,
        }
    }

    fn config(&self, expected_host_key: Option<String>) -> SshConfig {
        SshConfig {
            expected_host_key,
            ..password_config(self.port, &self.password)
        }
    }
}

#[tokio::test]
async fn connect_fails_when_nothing_is_listening() {
    // Bind then drop to obtain a port that refuses connections.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let result = within(SshClient::connect(password_config(
        port,
        &random_password(),
    )))
    .await;
    assert!(result.is_err(), "connecting to a closed port must fail");
}

#[tokio::test]
async fn password_auth_rejects_wrong_and_accepts_correct() {
    let server = PasswordServer::start(Behavior::default()).await;

    let wrong = within(SshClient::connect(password_config(
        server.port,
        &format!("{}!", server.password),
    )))
    .await;
    assert!(wrong.is_err(), "a wrong password must be rejected");

    let ssh = within(SshClient::connect(server.config(None)))
        .await
        .expect("the correct password authenticates");
    within(ssh.disconnect()).await.expect("disconnect");
}

#[tokio::test]
async fn publickey_auth_rejects_other_keys_and_accepts_the_authorized_one() {
    let authorized = generate_ed25519_keypair().unwrap();
    let other = generate_ed25519_keypair().unwrap();
    let port = start_server(Behavior {
        accept_public_key: Some(authorized.public_openssh.clone()),
        ..Default::default()
    })
    .await;

    let rejected = within(SshClient::connect(key_config(port, &other.private_openssh))).await;
    assert!(rejected.is_err(), "an unauthorized key must be rejected");

    let ssh = within(SshClient::connect(key_config(
        port,
        &authorized.private_openssh,
    )))
    .await
    .expect("the authorized key authenticates");
    within(ssh.disconnect()).await.expect("disconnect");
}

#[tokio::test]
async fn exec_captures_stdout_and_zero_exit_code() {
    let server = PasswordServer::start(Behavior {
        exec_stdout: b"deploy\n".to_vec(),
        exec_exit_status: 0,
        ..Default::default()
    })
    .await;

    let ssh = within(SshClient::connect(server.config(None)))
        .await
        .unwrap();
    let out = within(ssh.exec(&Script::from_code("id -un")))
        .await
        .expect("exec");
    assert_eq!(out.stdout, "deploy\n");
    assert_eq!(out.exit_code, 0);
    assert!(out.success());
    let _ = within(ssh.disconnect()).await;
}

#[tokio::test]
async fn exec_propagates_a_nonzero_exit_code() {
    let server = PasswordServer::start(Behavior {
        exec_exit_status: 7,
        ..Default::default()
    })
    .await;

    let ssh = within(SshClient::connect(server.config(None)))
        .await
        .unwrap();
    let out = within(ssh.exec(&Script::from_code("false")))
        .await
        .expect("exec");
    assert_eq!(out.exit_code, 7);
    assert!(
        !out.success(),
        "a non-zero exit code must not be reported as success"
    );
    let _ = within(ssh.disconnect()).await;
}

#[tokio::test]
async fn a_session_opened_ahead_runs_its_command() {
    let server = PasswordServer::start(Behavior {
        exec_stdout: b"deploy\n".to_vec(),
        exec_exit_status: 0,
        ..Default::default()
    })
    .await;

    let ssh = within(SshClient::connect(server.config(None)))
        .await
        .unwrap();
    let session = within(ssh.open_session()).await.expect("open");
    let out = within(session.exec_with_stdin(&Script::from_code("id -un"), b"input"))
        .await
        .expect("exec");
    assert_eq!(out.stdout, "deploy\n");
    assert!(out.success());
    let _ = within(ssh.disconnect()).await;
}

#[tokio::test]
async fn exec_missing_exit_status_fails_closed() {
    let server = PasswordServer::start(Behavior {
        exec_without_status: true,
        ..Default::default()
    })
    .await;
    let ssh = within(SshClient::connect(server.config(None)))
        .await
        .unwrap();
    assert!(
        within(ssh.exec(&Script::from_code("mutate")))
            .await
            .is_err()
    );
    let _ = within(ssh.disconnect()).await;
}

#[tokio::test]
async fn exec_signaled_command_is_not_reported_as_success() {
    // A remote process killed by a signal (OOM killer, operator kill) sends an
    // exit-signal, not an exit-status. It must surface as a failure so a
    // half-finished ansible-playbook is never treated as a clean success.
    let server = PasswordServer::start(Behavior {
        exec_exit_signal: Some(russh::Sig::KILL),
        ..Default::default()
    })
    .await;

    let ssh = within(SshClient::connect(server.config(None)))
        .await
        .unwrap();
    let out = within(ssh.exec(&Script::from_code("ansible-playbook site.yml")))
        .await
        .expect("exec");
    assert!(
        !out.success(),
        "a command killed by a signal must not be reported as success"
    );
    assert_eq!(out.exit_code, 137, "SIGKILL maps to 128 + 9");
    let _ = within(ssh.disconnect()).await;
}

/// A script crosses a real SSH channel to a server that runs it: its
/// values arrive intact, then the input that follows it.
#[cfg(unix)]
#[tokio::test]
async fn a_script_and_its_input_cross_the_channel_intact() {
    let server = PasswordServer::start(Behavior {
        run_locally: true,
        ..Default::default()
    })
    .await;
    let ssh = within(SshClient::connect(server.config(None)))
        .await
        .unwrap();
    let mut script = Script::new();
    script.var("VALUE", "it's $(id) `id` \\ \n").unwrap();
    script.line("printf '[%s]' \"$VALUE\"; exit 3");
    let out = within(ssh.exec(&script)).await.expect("exec");
    assert_eq!(out.stdout, "[it's $(id) `id` \\ \n]");
    assert_eq!(out.exit_code, 3);

    let input = vec![b'x'; 300_000];
    let session = within(ssh.open_session()).await.unwrap();
    let out = within(session.exec_with_stdin(&Script::from_code("wc -c"), &input))
        .await
        .expect("exec");
    assert_eq!(out.stdout.trim(), "300000");

    let mut chunks = Vec::new();
    let code = within(
        ssh.exec_streaming(&Script::from_code("echo streamed"), |chunk| {
            chunks.push(chunk)
        }),
    )
    .await
    .expect("exec");
    assert_eq!(code, 0);
    assert!(
        chunks
            .iter()
            .any(|chunk| matches!(chunk, super::SshChunk::Stdout(bytes) if bytes == b"streamed\n"))
    );
    let _ = within(ssh.disconnect()).await;
}

#[tokio::test]
async fn host_key_tofu_captures_then_pins() {
    let server = PasswordServer::start(Behavior::default()).await;

    // First contact: accept any key and capture its fingerprint for pinning.
    let ssh = within(SshClient::connect(server.config(None)))
        .await
        .expect("first contact accepts the host key");
    assert_eq!(
        ssh.host_key_fingerprint().as_deref(),
        Some(server.fingerprint.as_str())
    );
    within(ssh.disconnect()).await.expect("disconnect");

    // Pinned to the same key: accepted.
    let ssh = within(SshClient::connect(
        server.config(Some(server.fingerprint.clone())),
    ))
    .await
    .expect("the pinned host key is accepted");
    within(ssh.disconnect()).await.expect("disconnect");

    // Pinned to a different key: rejected, a changed host key is a possible MITM.
    let result = within(SshClient::connect(server.config(Some(
        "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
    ))))
    .await;
    assert!(
        result.is_err(),
        "a changed host key must be rejected (MITM protection)"
    );
}

#[tokio::test]
async fn upload_writes_a_multi_packet_payload_intact() {
    let files = SftpFiles::default();
    let server = PasswordServer::start(Behavior {
        sftp_files: files.clone(),
        ..Default::default()
    })
    .await;
    // Several times larger than an SFTP write packet, so the client splits
    // it into multiple writes that must land at their own offsets.
    let payload: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();

    let ssh = within(SshClient::connect(server.config(None)))
        .await
        .unwrap();
    within(ssh.upload("/opt/fadogen/bundle.tar", &payload))
        .await
        .expect("upload");
    within(ssh.disconnect()).await.expect("disconnect");

    let files = files.lock().unwrap();
    assert_eq!(
        files.get("/opt/fadogen/bundle.tar").map(Vec::len),
        Some(payload.len())
    );
    assert!(
        files["/opt/fadogen/bundle.tar"] == payload,
        "uploaded bytes must match"
    );
}

#[tokio::test]
async fn upload_replaces_a_longer_existing_file() {
    let files = SftpFiles::default();
    let server = PasswordServer::start(Behavior {
        sftp_files: files.clone(),
        ..Default::default()
    })
    .await;

    let ssh = within(SshClient::connect(server.config(None)))
        .await
        .unwrap();
    within(ssh.upload("/etc/fadogen/site.env", b"A=long-previous-value\n"))
        .await
        .expect("first upload");
    within(ssh.upload("/etc/fadogen/site.env", b"A=1\n"))
        .await
        .expect("second upload");
    within(ssh.disconnect()).await.expect("disconnect");

    assert_eq!(
        files
            .lock()
            .unwrap()
            .get("/etc/fadogen/site.env")
            .map(Vec::as_slice),
        Some(&b"A=1\n"[..]),
        "a shorter upload must not leave the previous tail behind"
    );
}
