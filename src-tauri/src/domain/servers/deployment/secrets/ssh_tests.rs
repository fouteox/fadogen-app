//! Real Podman secret mounts in the opt-in disposable deployment VM.
use super::*;
use crate::domain::servers::deployment::shared::DeploymentEnvironment;
use crate::domain::servers::deployment::{shared::DeploymentSiteService, shared_tests};
use crate::infra::ssh::{SshAuth, SshClient, SshConfig};
use crate::shared::shell::shell_quote;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Duration};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    host: String,
    port: u16,
    deploy_key: PathBuf,
    host_public_key: String,
    proxy_image: String,
}

async fn checked(ssh: &SshClient, command: &str) -> String {
    let output = ssh.exec_raw(command).await.unwrap();
    assert!(output.success(), "Secret fixture command failed");
    output.stdout.trim().into()
}

async fn mount(ssh: &SshClient, container: &str, name: &str, image: &str) {
    checked(ssh, &format!(
        "podman run -d --name {} --user 1000:1000 --secret {},type=mount,target=APP_SECRET,mode=0444 --entrypoint /bin/sh {} -c 'exec sleep 600'",
        shell_quote(container), shell_quote(name), shell_quote(image),
    )).await;
}

async fn verify_mount(ssh: &SshClient, container: &str, publication: &SecretPublication) {
    let digest: String = Sha256::digest(publication.value.0.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let actual = checked(
        ssh,
        &format!(
            "podman exec {} sha256sum /run/secrets/APP_SECRET",
            shell_quote(container)
        ),
    )
    .await;
    assert!(
        actual.starts_with(&digest),
        "Mounted value must match the persisted emission"
    );
    for command in [
        format!("podman exec {} cat /proc/1/environ", shell_quote(container)),
        format!("podman inspect {}", shell_quote(container)),
    ] {
        let metadata = checked(ssh, &command).await;
        assert!(
            !metadata.contains(&publication.value.0),
            "Secret must not appear in process or OCI environment"
        );
    }
}

#[tokio::test]
#[ignore = "requires the opt-in disposable VM SSH/ACME fixture"]
async fn site_secrets_over_real_ssh() {
    assert_eq!(
        std::env::var("FADOGEN_DISPOSABLE_DEPLOYMENT_TESTS").as_deref(),
        Ok("1")
    );
    let fixture: Fixture = serde_json::from_slice(
        &std::fs::read(std::env::var("FADOGEN_DEPLOYMENT_FIXTURE").unwrap()).unwrap(),
    )
    .unwrap();
    let fingerprint = russh::keys::PublicKey::from_openssh(&fixture.host_public_key)
        .unwrap()
        .fingerprint(Default::default())
        .to_string();
    let ssh = SshClient::connect(SshConfig {
        host: fixture.host,
        port: fixture.port,
        username: "deploy".into(),
        auth: SshAuth::PrivateKey {
            pem: std::fs::read_to_string(fixture.deploy_key).unwrap(),
            passphrase: None,
        },
        expected_host_key: Some(fingerprint),
    })
    .await
    .unwrap();
    checked(&ssh, "test -f /etc/fadogen-qualification-vm").await;
    // Output exceeds the SSH receive window before the server starts reading.
    let input = vec![b'x'; 8 * 1024 * 1024];
    let session = ssh.open_session().await.unwrap();
    // The input follows the framed script on the channel: the script's own
    // standard input starts exactly where the launcher stopped reading.
    let duplex = tokio::time::timeout(Duration::from_secs(30), session.exec_with_stdin(
        &crate::shared::shell::Script::from_code("python3 -c 'import sys; sys.stdout.write(\"y\" * 4194304); sys.stdout.flush(); print(len(sys.stdin.buffer.read()))'"), &input,
    )).await.expect("SSH input and output must not deadlock").unwrap();
    assert!(duplex.success());
    assert_eq!(duplex.stdout.len(), 4 * 1024 * 1024 + "8388608\n".len());
    assert!(duplex.stdout.ends_with("8388608\n"));

    let (db, key, team, server) = shared_tests::setup().await;
    let teams = || TeamService::with_key(db.clone(), key.clone());
    let (site, _) = DeploymentSiteService::new(teams())
        .link(
            &team,
            &server,
            shared_tests::request(),
            DeploymentEnvironment::Production,
            "Secret fixture".into(),
            None,
        )
        .await
        .unwrap();
    let registration = format!(".config/fadogen/sites/{}.json", site.id);
    ssh.upload(
        &registration,
        serde_json::to_string(&serde_json::json!({"id": site.id}))
            .unwrap()
            .as_bytes(),
    )
    .await
    .unwrap();
    let secrets = SiteSecretService::new(teams());
    secrets
        .generate_app_secret(&team, &server, &site.id)
        .await
        .unwrap();
    let (first, _) = secrets.publication(&team, &server, &site.id).await.unwrap();
    let first_name = remote::publish_over_ssh(&ssh, &first).await.unwrap();
    assert_eq!(
        remote::publish_over_ssh(&ssh, &first).await.unwrap(),
        first_name
    );
    let mut collision = first.clone();
    collision.value = SecretValue("f".repeat(64));
    let error = remote::publish_over_ssh(&ssh, &collision)
        .await
        .unwrap_err();
    assert!(!error.to_string().contains(&collision.value.0));
    assert!(!error.to_string().contains(&first.value.0));
    let old_container = format!("secret-old-{}", site.id);
    mount(&ssh, &old_container, &first_name, &fixture.proxy_image).await;
    verify_mount(&ssh, &old_container, &first).await;

    secrets
        .generate_app_secret(&team, &server, &site.id)
        .await
        .unwrap();
    let (second, _) = secrets.publication(&team, &server, &site.id).await.unwrap();
    let second_name = remote::publish_over_ssh(&ssh, &second).await.unwrap();
    assert_ne!(first_name, second_name);
    assert!(remote::publish_over_ssh(&ssh, &first).await.is_err());
    verify_mount(&ssh, &old_container, &first).await;
    let new_container = format!("secret-new-{}", site.id);
    mount(&ssh, &new_container, &second_name, &fixture.proxy_image).await;
    verify_mount(&ssh, &new_container, &second).await;
    checked(
        &ssh,
        &format!("podman rm -f {}", shell_quote(&new_container)),
    )
    .await;
    mount(&ssh, &new_container, &second_name, &fixture.proxy_image).await;
    verify_mount(&ssh, &new_container, &second).await;
    let metadata = checked(
        &ssh,
        &format!("cat .config/fadogen/site-secrets/{}.json", site.id),
    )
    .await;
    assert!(!metadata.contains(&first.value.0) && !metadata.contains(&second.value.0));
    checked(
        &ssh,
        &format!("touch .config/fadogen/sites/.removing-{}", site.id),
    )
    .await;
    assert!(remote::publish_over_ssh(&ssh, &second).await.is_err());
    checked(
        &ssh,
        &format!(
            "podman rm -f {} {}",
            shell_quote(&old_container),
            shell_quote(&new_container)
        ),
    )
    .await;
    // Fixture objects are removed only after both consumers are gone.
    checked(
        &ssh,
        &format!(
            "podman secret rm {} {}",
            shell_quote(&first_name),
            shell_quote(&second_name)
        ),
    )
    .await;
    checked(
        &ssh,
        &format!(
            "rm -f {} .config/fadogen/sites/.removing-{} .config/fadogen/site-secrets/{}.json",
            shell_quote(&registration),
            site.id,
            site.id
        ),
    )
    .await;
    eprintln!(
        "PASS: full-duplex SSH/EOF, immutable Podman objects, replay/collision/stale guards, non-root mounts, environment isolation and consumer recreation"
    );
}
