use super::*;

/// A fake `podman` answering `secret exists` and `secret create` from a
/// directory beside it, as the Engine's store would: `create` keeps its
/// standard input under the secret's name, and notes how many files the
/// Quadlet directory held when it ran. Every call is logged.
fn fake_secret_store(tools: &Path) {
    crate::shared::test_exec::write_executable(
        &tools.join("podman"),
        r#"#!/bin/sh
store="$(dirname "$0")/secrets"
mkdir -p "$store"
echo "$*" >> "$store/calls"
case "$1 $2" in
  "secret exists") [ -f "$store/$3" ] ;;
  "secret create")
    [ "$3" = --replace ] && [ "$5" = - ] || exit 2
    ls "$HOME/.config/containers/systemd" 2>/dev/null | wc -l | tr -d ' ' > "$store/$4.files-before"
    cat > "$store/$4" ;;
  *) exit 2 ;;
esac
"#,
        0o755,
    );
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "the fake podman is found through a PATH of the shell, which splits a Windows path at its drive colon"
)]
async fn a_batch_creates_a_missing_secret_byte_for_byte_before_any_file() {
    let scratch = tempfile::tempdir().unwrap();
    let tools = tempfile::tempdir().unwrap();
    let reference = tempfile::tempdir().unwrap();
    fake_secret_store(tools.path());
    let podman = ScratchHome::new(scratch.path(), None).with_tools(tools.path());
    // A content a shell would mangle if it ever read it as code or
    // through `echo`.
    let secret = PodmanSecret::content_addressed(
        "conf",
        "servers {\n\ttrusted '$HOME' \"`id`\" \\n %s\n}\n",
    );

    deposit_files(
        &podman,
        &[&secret],
        &[("web-php.container", "[Container]\nPod=web.pod\n")],
        reference.path(),
    )
    .await
    .unwrap();

    let store = tools.path().join("secrets");
    assert_eq!(
        std::fs::read_to_string(store.join(&secret.name)).unwrap(),
        secret.content
    );
    assert_eq!(
        std::fs::read_to_string(store.join(format!("{}.files-before", secret.name)))
            .unwrap()
            .trim(),
        "0"
    );
    assert_eq!(
        std::fs::read_to_string(
            scratch
                .path()
                .join(".config/containers/systemd/web-php.container")
        )
        .unwrap(),
        "[Container]\nPod=web.pod\n"
    );

    // Present, it is never written again.
    create_secrets(&podman, &[&secret]).await.unwrap();
    let calls = std::fs::read_to_string(store.join("calls")).unwrap();
    assert_eq!(
        calls.lines().collect::<Vec<_>>(),
        vec![
            format!("secret exists {}", secret.name),
            format!("secret create --replace {} -", secret.name),
            format!("secret exists {}", secret.name),
        ]
    );
}

/// A pod member mounting `secret`, which the deposit never starts.
fn member_mounting(name: &str, secret: &PodmanSecret) -> Unit {
    let mut unit = ContainerUnit::new(name, PinnedImage::new("docker.io/library/test", "1.0"));
    unit.pod = Some("web".into());
    unit.secrets = vec![SecretMount {
        secret: secret.clone(),
        target: "/etc/app/conf".into(),
    }];
    unit.into()
}

#[tokio::test]
async fn a_batch_creates_each_mounted_secret_once_in_its_own_call() {
    let dir = tempfile::tempdir().unwrap();
    let secret = PodmanSecret::content_addressed("conf", "a = 1\n");
    let units = vec![
        NetworkUnit::new("fadogen").into(),
        member_mounting("web-php", &secret),
        member_mounting("web-worker", &secret),
    ];
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit
        .ssh_output(ok_output("")); // daemon-reload

    let outcome = deposit_and_start(&podman, &units, dir.path(), None)
        .await
        .expect("the rollout succeeds");

    assert!(outcome.first_failure.is_none());
    let calls = podman.calls();
    assert_eq!(calls.len(), 2);
    let mut expected = secrets_script(&[&secret]).unwrap();
    expected.append(
        deposit_script(
            Channel::Machine,
            &units
                .iter()
                .map(|unit| (unit.file_name(), unit.render()))
                .collect::<Vec<_>>()
                .iter()
                .map(|(name, content)| (name.as_str(), content.as_str()))
                .collect::<Vec<_>>(),
        )
        .unwrap(),
    );
    assert_eq!(
        calls[0],
        PodmanCall::Ssh {
            command: vec!["sh".to_string()],
            stdin: Some(expected.render()),
        }
    );
    assert_eq!(calls[0].script_var("SECRETS").as_deref(), Some("1"));
}

#[tokio::test]
async fn a_skipped_file_still_gets_its_secret_created() {
    // A reset of the Engine's storage loses the secret while the
    // Quadlet directory keeps every file: the short-circuit skips the
    // write, never the secret.
    let dir = tempfile::tempdir().unwrap();
    let secret = PodmanSecret::content_addressed("conf", "a = 1\n");
    let units = vec![member_mounting("web-php", &secret)];
    std::fs::write(dir.path().join(units[0].file_name()), units[0].render()).unwrap();
    let inventory: std::collections::HashSet<String> =
        units.iter().map(Quadlet::file_name).collect();
    let podman = ScriptedPodman::new().ssh_output(ok_output("")); // the secrets alone

    let outcome = deposit_and_start(&podman, &units, dir.path(), Some(&inventory))
        .await
        .expect("the rollout succeeds");

    assert!(outcome.first_failure.is_none());
    assert!(outcome.failed_files.is_empty());
    assert_eq!(
        podman.calls(),
        vec![PodmanCall::Ssh {
            command: vec!["sh".to_string()],
            stdin: Some(secrets_script(&[&secret]).unwrap().render()),
        }]
    );
}

#[tokio::test]
async fn a_secret_that_cannot_be_created_leaves_every_unit_mounting_it_unconfirmed() {
    let dir = tempfile::tempdir().unwrap();
    let secret = PodmanSecret::content_addressed("conf", "a = 1\n");
    let mut standalone = ContainerUnit::new(
        "mounting",
        PinnedImage::new("docker.io/library/test", "1.0"),
    );
    standalone.secrets = vec![SecretMount {
        secret: secret.clone(),
        target: "/etc/app/conf".into(),
    }];
    let units = vec![
        member_mounting("web-php", &secret),
        standalone.into(),
        container("standalone"),
    ];
    for unit in &units {
        std::fs::write(dir.path().join(unit.file_name()), unit.render()).unwrap();
    }
    let inventory: std::collections::HashSet<String> =
        units.iter().map(Quadlet::file_name).collect();
    let podman = ScriptedPodman::new()
        .ssh_output(failed_output("no space left on device")) // the secrets
        .ssh_output(ok_output("")); // start standalone.service

    let outcome = deposit_and_start(&podman, &units, dir.path(), Some(&inventory))
        .await
        .expect("only a broken boundary aborts the rollout");

    assert!(matches!(
        outcome.first_failure,
        Some(ServiceError::UnitFailed { ref detail, .. }) if detail == "no space left on device"
    ));
    assert_eq!(
        outcome.failed_files,
        ["web-php.container", "mounting.container"]
            .into_iter()
            .map(str::to_string)
            .collect()
    );
    // The container mounting the secret is not started, the other is.
    assert_eq!(
        podman.calls()[1],
        PodmanCall::ssh(&["systemctl", "--user", "start", "standalone.service"])
    );
}
