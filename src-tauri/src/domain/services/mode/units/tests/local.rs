use super::*;

#[test]
fn the_quadlet_dir_follows_the_channel() {
    assert_eq!(
        quadlet_dir(Channel::Machine),
        "~/.config/containers/systemd"
    );
    assert_eq!(
        quadlet_dir(Channel::Local),
        r#""${XDG_CONFIG_HOME:-$HOME/.config}/containers/systemd""#
    );
}

#[tokio::test]
async fn a_local_deposit_lands_under_the_home_config_without_xdg_config_home() {
    // A home with a space: the directory is expanded inside double
    // quotes, so the expansion is never re-split.
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home dir");
    std::fs::create_dir(&home).unwrap();
    let reference = tempfile::tempdir().unwrap();
    let podman = ScratchHome::new(&home, None);

    deposit_files(
        &podman,
        &[],
        &[
            ("web.pod", "[Pod]\nPodName=web\n"),
            ("web-php.container", "[Container]\nPod=web.pod\n"),
        ],
        reference.path(),
    )
    .await
    .unwrap();

    let dir = home.join(".config/containers/systemd");
    assert_eq!(
        std::fs::read_to_string(dir.join("web.pod")).unwrap(),
        "[Pod]\nPodName=web\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("web-php.container")).unwrap(),
        "[Container]\nPod=web.pod\n"
    );
}

#[tokio::test]
async fn a_local_deposit_follows_xdg_config_home_when_it_is_set() {
    // The generator reads `$XDG_CONFIG_HOME/containers/systemd` first:
    // a user who moved it moved the directory the deposit must reach.
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    let xdg = scratch.path().join("moved config");
    std::fs::create_dir(&home).unwrap();
    let reference = tempfile::tempdir().unwrap();
    let podman = ScratchHome::new(&home, Some(&xdg));

    deposit_files(&podman, &[], &[("web.pod", "[Pod]\n")], reference.path())
        .await
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(xdg.join("containers/systemd/web.pod")).unwrap(),
        "[Pod]\n"
    );
    assert!(!home.join(".config").exists());
}

#[tokio::test]
async fn the_local_listing_and_removal_reach_the_deposited_files() {
    let scratch = tempfile::tempdir().unwrap();
    let reference = tempfile::tempdir().unwrap();
    let podman = ScratchHome::new(scratch.path(), None);
    assert!(quadlet_dir_listing(&podman).await.unwrap().is_empty());

    deposit_files(
        &podman,
        &[],
        &[
            ("web.pod", "[Pod]\n"),
            ("old name.container", "[Container]\n"),
        ],
        reference.path(),
    )
    .await
    .unwrap();
    assert_eq!(
        quadlet_dir_listing(&podman).await.unwrap(),
        ["web.pod", "old name.container"]
            .into_iter()
            .map(str::to_string)
            .collect()
    );

    // A file a killed VM left empty reads as absent, so the redeposit
    // rewrites it and its pod reads as never booted (issue #235).
    let truncated = quadlet_target(podman.channel(), "web.pod");
    let emptied = podman.ssh(&[":", ">", &truncated], None).await.unwrap();
    assert!(emptied.success(), "{}", emptied.stderr);
    assert_eq!(
        quadlet_dir_listing(&podman).await.unwrap(),
        std::iter::once("old name.container".to_string()).collect()
    );
    deposit_files(&podman, &[], &[("web.pod", "[Pod]\n")], reference.path())
        .await
        .unwrap();

    let target = quadlet_target(podman.channel(), "old name.container");
    let removed = podman.ssh(&["rm", "-f", &target], None).await.unwrap();
    assert!(removed.success(), "{}", removed.stderr);
    assert_eq!(
        quadlet_dir_listing(&podman).await.unwrap(),
        std::iter::once("web.pod".to_string()).collect()
    );
}

#[test]
fn a_quadlet_target_quotes_the_file_name_after_the_channel_dir() {
    assert_eq!(
        quadlet_target(Channel::Machine, "old name.pod"),
        "~/.config/containers/systemd/'old name.pod'"
    );
    assert_eq!(
        quadlet_target(Channel::Local, "old name.pod"),
        r#""${XDG_CONFIG_HOME:-$HOME/.config}/containers/systemd"/'old name.pod'"#
    );
}

#[tokio::test]
async fn the_local_channel_removes_a_retired_unit_from_the_local_quadlet_dir() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("mailpit.container"), "[Container]\n").unwrap();
    let podman = ScriptedPodman::on(Channel::Local)
        .ssh_output(ok_output("")) // stop mailpit.service
        .ssh_output(ok_output("")) // rm the deposited file
        .ssh_output(ok_output("")); // daemon-reload

    assert!(remove_retired_units(&podman, dir.path()).await.unwrap());

    assert_eq!(
        podman.calls()[1],
        PodmanCall::ssh(&[
            "rm",
            "-f",
            r#""${XDG_CONFIG_HOME:-$HOME/.config}/containers/systemd"/'mailpit.container'"#,
        ])
    );
}

#[tokio::test]
async fn the_scripted_local_channel_sees_the_local_quadlet_dir() {
    let podman = ScriptedPodman::on(Channel::Local).ssh_output(ok_output(""));
    quadlet_dir_listing(&podman).await.unwrap();
    let dir = r#""${XDG_CONFIG_HOME:-$HOME/.config}/containers/systemd""#;
    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ssh(&[
            "test",
            "!",
            "-d",
            dir,
            "||",
            "find",
            dir,
            "-mindepth",
            "1",
            "-maxdepth",
            "1",
            "-type",
            "f",
            "!",
            "-empty",
            "-exec",
            "basename",
            "{}",
            "\\;",
        ])]
    );
}
