use super::*;

#[tokio::test]
async fn deposit_and_start_writes_references_deposits_reloads_then_starts_containers() {
    let dir = tempfile::tempdir().unwrap();
    let reference_dir = dir.path().join("units");
    let units = test_units();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit of both files
        .ssh_output(ok_output("")) // daemon-reload
        .ssh_output(ok_output("")); // restart standalone.service (first deposit: no copy yet)

    deposit_and_start(&podman, &units, &reference_dir, None)
        .await
        .unwrap();

    assert_eq!(
        podman.calls(),
        vec![
            batch_deposit_call(&[
                ("fadogen.network", &units[0].render()),
                ("standalone.container", &units[1].render()),
            ]),
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"]),
            PodmanCall::ssh(&["systemctl", "--user", "restart", "standalone.service"]),
        ]
    );
    // Reference copies mirror what was deposited.
    for unit in &units {
        let copy = std::fs::read_to_string(reference_dir.join(unit.file_name())).unwrap();
        assert_eq!(copy, unit.render());
    }
}

#[tokio::test]
async fn an_unchanged_unit_present_remotely_is_not_redeposited() {
    // The startup used to rewrite every identical file at every launch
    // (2N ssh for nothing): a copy that records the exact rendering
    // proves the remote content, it only ever advances after a
    // confirmed write, and the pre-deposit listing proves the file
    // still exists. Nothing to write, nothing to reload: the launch
    // goes straight to the start gesture (issue #58).
    let dir = tempfile::tempdir().unwrap();
    let units = test_units();
    for unit in &units {
        std::fs::write(dir.path().join(unit.file_name()), unit.render()).unwrap();
    }
    let inventory: std::collections::HashSet<String> =
        units.iter().map(Quadlet::file_name).collect();
    let podman = ScriptedPodman::new().ssh_output(ok_output("")); // start standalone.service

    let outcome = deposit_and_start(&podman, &units, dir.path(), Some(&inventory))
        .await
        .expect("the rollout succeeds");

    assert!(outcome.first_failure.is_none());
    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "start",
            "standalone.service"
        ])]
    );
}

#[tokio::test]
async fn an_unchanged_unit_missing_remotely_is_redeposited() {
    // A recreated Machine lost the file without touching the host copy:
    // the identical copy proves nothing about the remote side, and the
    // short-circuit must not leave the directory empty forever.
    let dir = tempfile::tempdir().unwrap();
    let units = test_units();
    for unit in &units {
        std::fs::write(dir.path().join(unit.file_name()), unit.render()).unwrap();
    }
    let inventory: std::collections::HashSet<String> =
        std::iter::once("standalone.container".to_string()).collect();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit of fadogen.network only
        .ssh_output(ok_output("")) // daemon-reload
        .ssh_output(ok_output("")); // start standalone.service

    deposit_and_start(&podman, &units, dir.path(), Some(&inventory))
        .await
        .expect("the rollout succeeds");

    assert_eq!(
        podman.calls(),
        vec![
            batch_deposit_call(&[("fadogen.network", &units[0].render())]),
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"]),
            PodmanCall::ssh(&["systemctl", "--user", "start", "standalone.service"]),
        ]
    );
}

#[tokio::test]
async fn without_an_inventory_every_unit_is_deposited() {
    // No listing, no proof of remote presence: the short-circuit needs
    // both sides, so every file is written, the pre-#58 behavior.
    let dir = tempfile::tempdir().unwrap();
    let units = test_units();
    for unit in &units {
        std::fs::write(dir.path().join(unit.file_name()), unit.render()).unwrap();
    }
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit of both files
        .ssh_output(ok_output("")) // daemon-reload
        .ssh_output(ok_output("")); // start standalone.service

    deposit_and_start(&podman, &units, dir.path(), None)
        .await
        .expect("the rollout succeeds");

    assert_eq!(podman.calls().len(), 3);
    assert!(matches!(
        &podman.calls()[0],
        PodmanCall::Ssh { command, stdin: Some(_) } if command == &["sh".to_string()]
    ));
}

#[cfg(unix)]
#[test]
fn a_deposited_file_carries_its_content_byte_for_byte() {
    // The content is a value, never a line of the script: a line that
    // would have closed a heredoc, a quote, a missing final newline
    // and a `$` all land as they were rendered.
    let scratch = tempfile::tempdir().unwrap();
    let files = [
        (
            "a'b.container",
            "FADOGEN_UNIT_EOF\nExec=echo '$HOME' `id`\n",
        ),
        ("c.container", "no final newline"),
    ];
    let script = deposit_script(Channel::Local, &files).unwrap();
    let output = std::process::Command::new("sh")
        .arg("-c")
        .arg(String::from_utf8(script.render()).unwrap())
        .env("HOME", scratch.path())
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let dir = scratch.path().join(".config/containers/systemd");
    for (name, content) in files {
        assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), content);
    }
}
