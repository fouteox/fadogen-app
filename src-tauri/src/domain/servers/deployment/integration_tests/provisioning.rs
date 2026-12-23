use super::*;

/// Re-provisions `server` through the app's real admin runner, with the
/// fixture's public keys, and returns every task header that reported a
/// change, in order.
pub(super) async fn reprovision(
    db: &sqlx::SqlitePool,
    mut server: Server,
    fixture: &Fixture,
) -> Vec<String> {
    use crate::domain::servers::provisioning::{model::ProvisioningEvent, service};

    let public = |key: &PathBuf| {
        Some(
            std::fs::read_to_string(key.with_extension("pub"))
                .unwrap()
                .trim()
                .to_string(),
        )
    };
    server.managed_public_key = public(&fixture.deploy_key);
    server.admin_public_key = public(&fixture.admin_key);
    let mut task = String::new();
    let mut changed = Vec::new();
    service::reprovision(db, server, CancellationToken::new(), |event| {
        if let ProvisioningEvent::Log(line) = event {
            if let Some(header) = line
                .strip_prefix("TASK [")
                .or_else(|| line.strip_prefix("RUNNING HANDLER ["))
            {
                task = header.split(']').next().unwrap_or(header).to_owned();
            } else if line.starts_with("changed:") && changed.last() != Some(&task) {
                changed.push(task.clone());
            }
        }
    })
    .await
    .unwrap();
    changed
}

#[tokio::test]
#[ignore = "requires the opt-in disposable VM SSH/ACME fixture"]
async fn reprovisioning_converges_over_real_ssh() {
    let Connected {
        fixture,
        db,
        server,
        ssh,
        ..
    } = connect_fixture().await;
    for task in reprovision(&db, server.clone(), &fixture).await {
        eprintln!("MEASURED: the first re-provisioning changed {task}");
    }
    let changed = reprovision(&db, server, &fixture).await;
    for task in &changed {
        eprintln!("MEASURED: the second re-provisioning changed {task}");
    }
    // The second pass must leave the rootless runtime and the firewall as
    // they are, so a running proxy or connector is never restarted.
    let disruptive: Vec<&String> = changed
        .iter()
        .filter(|task| {
            ["podman : ", "rootless_network : ", "firewall : ", "sshd : "]
                .iter()
                .any(|role| task.starts_with(role))
                || task.as_str() == "Protect the deploy home"
        })
        .collect();
    assert!(
        disruptive.is_empty(),
        "the second re-provisioning changed {disruptive:?}"
    );
    assert_eq!(
        checked(&ssh, "stat -c '%U %G %a' /home/deploy")
            .await
            .trim(),
        "deploy deploy 700"
    );
    eprintln!(
        "QUALIFIED: a second re-provisioning changes neither Podman, the firewall, sshd nor deploy's home"
    );
}
