use super::*;

#[tokio::test]
async fn the_local_channel_blindly_removes_from_the_local_quadlet_dir() {
    use crate::infra::podman::Channel;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman};
    let dir = tempfile::tempdir().unwrap();
    let done = || crate::infra::podman::CommandOutput {
        code: Some(0),
        ..Default::default()
    };
    let podman = ScriptedPodman::on(Channel::Local)
        .ssh_output(done()) // rm the volume file
        .ssh_output(done()); // daemon-reload

    blind_remove_identity(
        &podman,
        dir.path(),
        "ghost",
        &["fadogen-ghost-db.volume".to_string()],
    )
    .await
    .unwrap();

    assert_eq!(
        podman.calls()[0],
        PodmanCall::ssh(&[
            "rm",
            "-f",
            r#""${XDG_CONFIG_HOME:-$HOME/.config}/containers/systemd"/'fadogen-ghost-db.volume'"#,
        ])
    );
}

#[tokio::test]
async fn orphan_removal_reclaims_a_living_slug_held_by_a_ghost_identity() {
    // The ghost files of a deleted project whose slug a living project
    // reuses: same names, other identity. The `.pod` identity line
    // arbitrates, a living slug whose deposited pod carries another
    // key loses the whole file family to the orphan removal, and the
    // living project deposits its own files afterwards (review of
    // PR #63).
    let (_dir, pool, reference_dir) = setup().await;
    let reborn = create_project(&pool, "reborn", "8.4", None).await;
    let living_key = volume_key(&reborn.id).expect("usable id");
    std::fs::write(
        reference_dir.join("fadogen-reborn.pod"),
        "# FadogenProject=deadbeef\n[Pod]\nPodName=fadogen-reborn\n\n[Install]\nWantedBy=default.target\n",
    )
    .unwrap();
    std::fs::write(
        reference_dir.join("fadogen-reborn-php.container"),
        "[Container]\n",
    )
    .unwrap();
    std::fs::write(
        reference_dir.join("fadogen-reborn-deadbeef-mariadb11-data.volume"),
        "[Volume]\n",
    )
    .unwrap();
    std::fs::write(reference_dir.join("fadogen-reborn.applied"), "#").unwrap();
    // A volume already keyed by the living identity survives.
    let living_volume = format!("fadogen-reborn-{living_key}-mariadb11-data.volume");
    std::fs::write(reference_dir.join(&living_volume), "[Volume]\n").unwrap();
    let podman = crate::infra::podman::fake::ScriptedPodman::new()
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        })
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        })
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        });

    let removed = remove_orphan_project_units(&podman, &pool, &reference_dir)
        .await
        .unwrap();

    assert!(removed);
    for name in [
        "fadogen-reborn.pod",
        "fadogen-reborn-php.container",
        "fadogen-reborn-deadbeef-mariadb11-data.volume",
        "fadogen-reborn.applied",
    ] {
        assert!(!reference_dir.join(name).exists(), "{name} must be gone");
    }
    assert!(reference_dir.join(&living_volume).is_file());
}

#[tokio::test]
async fn blind_removal_reclaims_remote_residue_without_any_host_file() {
    // A first deposit stranded remote Quadlets before ANY host
    // reference copy was written, then the project was deleted, its
    // deletion tombstone is the only trace: every catalog shape for
    // that identity is stopped and removed remotely, and the tombstone
    // is consumed (review of PR #63).
    let (_dir, pool, reference_dir) = setup().await;
    write_deletion_tombstone(&reference_dir, "goneblind", "deadbeef").unwrap();
    let podman = crate::infra::podman::fake::ScriptedPodman::new()
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(5),
            ..Default::default()
        }) // stop of the pod service: not loaded, tolerated
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        }) // rm -f of every catalog shape
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        }); // daemon-reload

    let removed = remove_orphan_project_units(&podman, &pool, &reference_dir)
        .await
        .unwrap();

    assert!(removed);
    assert!(!reference_dir.join("fadogen-goneblind.tombstone").exists());
    let calls = podman.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        calls[0],
        crate::infra::podman::fake::PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "stop",
            "fadogen-goneblind-pod.service",
        ])
    );
    match &calls[1] {
        crate::infra::podman::fake::PodmanCall::Ssh { command, .. } => {
            assert_eq!(command[0], "rm");
            assert!(
                command
                    .iter()
                    .any(|arg| arg.contains("fadogen-goneblind.pod"))
            );
            assert!(
                command
                    .iter()
                    .any(|arg| arg.contains("fadogen-goneblind-php.container"))
            );
            assert!(
                command
                    .iter()
                    .any(|arg| arg.contains("fadogen-goneblind-deadbeef-mariadb11-data.volume"))
            );
        }
        other => panic!("expected an ssh rm, got {other:?}"),
    }
    assert_eq!(
        calls[2],
        crate::infra::podman::fake::PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
    );
}

#[tokio::test]
async fn orphan_removal_reclaims_a_living_slug_family_without_a_pod_copy() {
    // A deleted project's partial deposit left member copies but no
    // `.pod`, and a NEW project reuses the hostname: without the
    // identity bearer the family cannot prove its owner, and
    // preserving it would let the next deposit adopt the old workload.
    // Reclaimed conservatively, a living project's own partial
    // residue is redeposited whole by its next rollout (review of
    // PR #63).
    let (_dir, pool, reference_dir) = setup().await;
    create_project(&pool, "reclaimed", "8.4", None).await;
    std::fs::write(
        reference_dir.join("fadogen-reclaimed-php.container"),
        "[Container]\n",
    )
    .unwrap();
    let podman = crate::infra::podman::fake::ScriptedPodman::new()
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        })
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        })
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        });

    let removed = remove_orphan_project_units(&podman, &pool, &reference_dir)
        .await
        .unwrap();

    assert!(removed);
    assert!(
        !reference_dir
            .join("fadogen-reclaimed-php.container")
            .exists()
    );
}

#[tokio::test]
async fn orphan_removal_reclaims_members_left_without_a_pod_copy() {
    // A partial deposit can land member copies while the pod file
    // failed and was repaired away: once the project row is deleted,
    // the residue has NO `.pod` copy and a scan keyed on pods alone
    // would report a clean sweep forever. Any catalog-shaped file names
    // the orphan slug (review of PR #63).
    let (_dir, pool, reference_dir) = setup().await;
    std::fs::write(
        reference_dir.join("fadogen-gonemember-php.container"),
        "[Container]\n",
    )
    .unwrap();
    std::fs::write(
        reference_dir.join("fadogen-gonemember-deadbeef-mariadb11-data.volume"),
        "[Volume]\n",
    )
    .unwrap();
    let podman = crate::infra::podman::fake::ScriptedPodman::new()
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        })
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        })
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        });

    let removed = remove_orphan_project_units(&podman, &pool, &reference_dir)
        .await
        .unwrap();

    assert!(removed);
    assert!(
        !reference_dir
            .join("fadogen-gonemember-php.container")
            .exists()
    );
    assert!(
        !reference_dir
            .join("fadogen-gonemember-deadbeef-mariadb11-data.volume")
            .exists()
    );
}
