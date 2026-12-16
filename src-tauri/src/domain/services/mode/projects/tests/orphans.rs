use super::*;

#[test]
fn orphan_units_derive_from_the_pod_stems_and_the_emitted_shapes() {
    // A deleted project's volume_key is no longer in the database: the
    // orphan slugs derive from the reference `.pod` stems, and every
    // file is attributed by the shapes the catalog actually emits,
    // a plain `fadogen-app-` prefix match would swallow the files of the
    // living `app-db` project (review of PR #59).
    let dir = tempfile::tempdir().unwrap();
    let reference_dir = dir.path();
    for name in [
        "fadogen-app.pod",
        "fadogen-app-php.container",
        "fadogen-app-aaaa1111-mariadb11-data.volume",
        "fadogen-app.applied",
        "fadogen-app-db-php.container",
        "fadogen-app-db.applied",
        "mailpit.container",
        "fadogen.network",
    ] {
        std::fs::write(reference_dir.join(name), "").unwrap();
    }
    std::fs::write(
        reference_dir.join("fadogen-app-db.pod"),
        "# FadogenProject=bbbb2222\n[Pod]\n",
    )
    .unwrap();
    let living: std::collections::HashMap<String, String> =
        [("app-db".to_string(), "bbbb2222".to_string())].into();

    let orphans = orphan_project_units(reference_dir, &living).unwrap();

    // Removal order per slug: pod first, then volumes, then containers,
    // the removal stops in reverse, members before their pod.
    let names: Vec<String> = orphans.units.iter().map(Quadlet::file_name).collect();
    assert_eq!(
        names,
        [
            "fadogen-app.pod",
            "fadogen-app-aaaa1111-mariadb11-data.volume",
            "fadogen-app-php.container",
        ]
    );
    assert_eq!(
        orphans.markers,
        vec![reference_dir.join("fadogen-app.applied")]
    );
}

#[test]
fn orphan_units_never_swallow_a_living_member_behind_a_longer_orphan_slug() {
    // `fadogen-app-php.container` is the living `app` project's PHP member,
    // not a file of the deleted `app-php` project: a longest-slug prefix
    // rule would attribute it to the longer orphan and tear the living
    // project down (review of PR #63). Attribution follows the shapes
    // the catalog emits, a `.pod` carries the bare slug, a member
    // carries a known role, a volume a key and an engine, and a file a
    // living slug can own is never removed.
    let dir = tempfile::tempdir().unwrap();
    let reference_dir = dir.path();
    for name in [
        "fadogen-app-php.container",
        "fadogen-app.applied",
        "fadogen-app-php.pod",
        "fadogen-app-php-php.container",
        "fadogen-app-php.applied",
    ] {
        std::fs::write(reference_dir.join(name), "").unwrap();
    }
    std::fs::write(
        reference_dir.join("fadogen-app.pod"),
        "# FadogenProject=aaaa1111\n[Pod]\n",
    )
    .unwrap();
    let living: std::collections::HashMap<String, String> =
        [("app".to_string(), "aaaa1111".to_string())].into();

    let orphans = orphan_project_units(reference_dir, &living).unwrap();

    let names: Vec<String> = orphans.units.iter().map(Quadlet::file_name).collect();
    assert_eq!(
        names,
        ["fadogen-app-php.pod", "fadogen-app-php-php.container"]
    );
    assert_eq!(
        orphans.markers,
        vec![reference_dir.join("fadogen-app-php.applied")]
    );
}

#[tokio::test]
async fn orphan_removal_stops_removes_the_files_and_cleans_the_markers() {
    // A project deleted while its Units were deposited leaves a pod that
    // keeps running, holds its published port and comes back at every
    // Machine boot: the reconciliation removes the orphan files, the
    // named volumes in the Machine survive, only the Unit files go
    // (ADR 0017), and the host-side applied marker with them.
    let (_dir, pool, reference_dir) = setup().await;
    for (name, content) in [
        ("fadogen-ghost.pod", "[Pod]\n"),
        ("fadogen-ghost-php.container", "[Container]\n"),
        ("fadogen-ghost-aaaa1111-mariadb11-data.volume", "[Volume]\n"),
        ("fadogen-ghost.applied", "# config"),
    ] {
        std::fs::write(reference_dir.join(name), content).unwrap();
    }
    let podman = crate::infra::podman::fake::ScriptedPodman::new()
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        }) // stop
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        }) // rm
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        }); // daemon-reload

    let removed = remove_orphan_project_units(&podman, &pool, &reference_dir)
        .await
        .unwrap();
    // Something was removed: the caller must supersede any in-flight
    // startup snapshot, which still holds the deleted project resolved
    // (review of PR #63).
    assert!(removed);

    use crate::infra::podman::fake::PodmanCall;
    assert_eq!(
        podman.calls(),
        vec![
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-ghost-php.service",
                "fadogen-ghost-aaaa1111-mariadb11-data-volume.service",
                "fadogen-ghost-pod.service",
            ]),
            PodmanCall::ssh(&[
                "rm",
                "-f",
                &format!(
                    "{}/'fadogen-ghost.pod'",
                    crate::domain::services::mode::units::QUADLET_DIR
                ),
                &format!(
                    "{}/'fadogen-ghost-aaaa1111-mariadb11-data.volume'",
                    crate::domain::services::mode::units::QUADLET_DIR
                ),
                &format!(
                    "{}/'fadogen-ghost-php.container'",
                    crate::domain::services::mode::units::QUADLET_DIR
                ),
            ]),
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"]),
        ]
    );
    for name in [
        "fadogen-ghost.pod",
        "fadogen-ghost-php.container",
        "fadogen-ghost-aaaa1111-mariadb11-data.volume",
        "fadogen-ghost.applied",
    ] {
        assert!(!reference_dir.join(name).exists(), "{name} must be gone");
    }
}

#[tokio::test]
async fn orphan_removal_spares_a_living_project_even_with_a_missing_tree() {
    // A project whose tree is missing is skipped by the resolution but
    // NOT deleted: its Units and their desired state must survive the
    // reconciliation. Living slugs come from the whole database, not
    // from the resolved pods.
    let (_dir, pool, reference_dir) = setup().await;
    let ghost = create_project(&pool, "treeless", "8.4", None).await;
    std::fs::remove_dir_all(&ghost.path).unwrap();
    std::fs::write(
        reference_dir.join("fadogen-treeless.pod"),
        format!(
            "# FadogenProject={}\n[Pod]\n\n[Install]\nWantedBy=default.target\n",
            volume_key(&ghost.id).unwrap()
        ),
    )
    .unwrap();
    let podman = crate::infra::podman::fake::ScriptedPodman::new();

    let removed = remove_orphan_project_units(&podman, &pool, &reference_dir)
        .await
        .unwrap();

    // Nothing orphan: no remote call at all, the copy stays, and the
    // caller has no startup snapshot to supersede.
    assert!(!removed);
    assert!(podman.calls().is_empty());
    assert!(reference_dir.join("fadogen-treeless.pod").is_file());
}
