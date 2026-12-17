use super::*;

#[tokio::test]
async fn a_standing_deposit_token_disables_the_short_circuit() {
    // A previous batch died mid-write: the listing may show a file
    // whose remote content is truncated behind an unchanged copy. The
    // standing token invalidates the whole short-circuit, everything
    // is redeposited, and is consumed by the successful batch.
    let dir = tempfile::tempdir().unwrap();
    let units = test_units();
    for unit in &units {
        std::fs::write(dir.path().join(unit.file_name()), unit.render()).unwrap();
    }
    std::fs::write(dir.path().join(DEPOSIT_PENDING_TOKEN), b"").unwrap();
    let inventory: std::collections::HashSet<String> =
        units.iter().map(Quadlet::file_name).collect();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit of BOTH files
        .ssh_output(ok_output("")) // daemon-reload
        .ssh_output(ok_output("")); // start standalone.service

    deposit_and_start(&podman, &units, dir.path(), Some(&inventory))
        .await
        .expect("the rollout succeeds");

    assert_eq!(podman.calls().len(), 3);
    assert!(matches!(
        &podman.calls()[0],
        PodmanCall::Ssh { command, stdin: Some(_) } if command == &["sh".to_string()]
    ));
    assert!(!dir.path().join(DEPOSIT_PENDING_TOKEN).exists());
}

#[tokio::test]
async fn a_failed_batch_leaves_the_deposit_token_standing() {
    // `set -e` stopped somewhere unknowable, possibly mid-`cat`: the
    // token stays, so the next launch redeposits everything instead of
    // trusting the listing over a truncated remote file.
    let dir = tempfile::tempdir().unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(failed_output("disk full")) // batched deposit fails
        .ssh_output(ok_output("")); // daemon-reload
    deposit_and_start(&podman, &test_units(), dir.path(), None)
        .await
        .expect("only a broken boundary aborts");

    assert!(dir.path().join(DEPOSIT_PENDING_TOKEN).exists());
}

#[tokio::test]
async fn a_successful_batch_consumes_the_deposit_token() {
    let dir = tempfile::tempdir().unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit
        .ssh_output(ok_output("")) // daemon-reload
        .ssh_output(ok_output("")); // restart standalone.service
    deposit_and_start(&podman, &test_units(), dir.path(), None)
        .await
        .expect("the rollout succeeds");

    assert!(!dir.path().join(DEPOSIT_PENDING_TOKEN).exists());
}

#[tokio::test]
async fn a_raw_redeposit_never_consumes_the_deposit_token() {
    // The repair paths run `redeposit_raw_file` once per file of a
    // FAILED outer batch: consuming the shared token after one
    // successful file would let the next launch short-circuit the
    // batch's other, still-unconfirmed files for good. The token stays
    // until a full `deposit_and_start` reconfirms everything.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(DEPOSIT_PENDING_TOKEN), b"").unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // redeposit of the surviving copy
        .ssh_output(ok_output("")); // daemon-reload

    redeposit_raw_file(&podman, "fadogen-alpha.pod", "[Pod]\n", dir.path())
        .await
        .expect("the redeposit succeeds");

    assert!(dir.path().join(DEPOSIT_PENDING_TOKEN).exists());
}

#[tokio::test]
async fn a_failed_reload_keeps_the_deposit_token_standing() {
    // The remote files are complete but systemd never read them: a
    // next launch whose copies are current would short-circuit both
    // the deposit AND the reload, and the generator would never see
    // the files, `Unit not found` forever. The standing token makes
    // it redeposit and reload instead.
    let dir = tempfile::tempdir().unwrap();
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output("")) // batched deposit
        .ssh_output(failed_output("dbus timeout")); // daemon-reload fails
    deposit_and_start(&podman, &test_units(), dir.path(), None)
        .await
        .expect_err("the failed reload surfaces");

    assert!(dir.path().join(DEPOSIT_PENDING_TOKEN).exists());
}
