use super::*;

#[tokio::test]
async fn startup_starts_a_stopped_machine() {
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(false, false)])
        .start_result(Ok(()));
    let (emitter, states) = recording_emitter();
    let tokens = token_dir();

    let booted = ensure_started_at_startup(&podman, &emitter, Some(tokens.path()))
        .await
        .unwrap();

    // The app itself booted the Machine: the caller may start the
    // switched-on pods after the redeposit, a recreated VM has no
    // Quadlet files at boot, so systemd started nothing (ADR 0017's
    // boot semantics, delegated back to the app for this one launch).
    assert!(booted);
    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ListMachines, PodmanCall::StartDefaultMachine]
    );
    assert_eq!(emitted(&states), vec!["starting", "running"]);
    // The durable half of the returned flag: a kill between this boot
    // and the pod boot gestures, the whole image pre-pull, must leave
    // the token for the next launch to honor (issue #67).
    assert!(token_present(&tokens));
}

#[tokio::test]
async fn a_start_that_never_answers_asks_for_the_machine_to_be_recreated() {
    // A VM killed during its first boot never answers its ssh again:
    // the bounded start ends, and the error names the way out instead
    // of a bare timeout (issue #235).
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(false, false)])
        .start_result(Err(podman::PodmanError::Timeout {
            command: "machine start podman-machine-default".into(),
        }));
    let (emitter, states) = recording_emitter();

    let err = reconcile_for_switch(&podman, &emitter, None)
        .await
        .expect_err("the timeout surfaces");

    assert!(matches!(err, ServiceError::MachineStartTimedOut), "{err}");
    assert!(err.to_string().contains("podman machine rm -f"));
    assert_eq!(emitted(&states), vec!["starting", "stopped"]);
}

#[tokio::test]
async fn startup_writes_the_boot_token_before_a_start_that_fails() {
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(false, false)])
        .start_result(Err(command_failed("machine start", "qemu died")));
    let (emitter, _states) = recording_emitter();
    let tokens = token_dir();

    ensure_started_at_startup(&podman, &emitter, Some(tokens.path()))
        .await
        .expect_err("start failure surfaces");

    // Written BEFORE the start is driven: a kill during the boot itself
    // already leaves the durable trace (issue #67).
    assert!(token_present(&tokens));
}

#[tokio::test]
async fn startup_never_creates_an_absent_machine() {
    let podman = ScriptedPodman::new().machines(vec![]);
    let (emitter, states) = recording_emitter();
    let tokens = token_dir();

    let err = ensure_started_at_startup(&podman, &emitter, Some(tokens.path()))
        .await
        .expect_err("absent machine is an error at startup");

    assert!(matches!(err, ServiceError::MachineAbsent));
    assert_eq!(podman.calls(), vec![PodmanCall::ListMachines]);
    assert!(emitted(&states).is_empty());
    // Startup never boots an absent Machine: nothing owed, no token.
    assert!(!token_present(&tokens));
}

#[tokio::test]
async fn startup_waits_for_a_machine_already_starting() {
    // The deposit and the pod reconciliation run right after this
    // returns: on a Machine still booting (started by another actor),
    // ssh and systemd are not ready, the rollout would fail once and
    // nothing retries until the next launch. The startup waits for
    // Running exactly like the switch's reconcile does.
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(false, true)])
        .machines(vec![default_machine(true, false)])
        .ssh_output(answered());
    let (emitter, _states) = recording_emitter();
    let tokens = token_dir();

    let booted = ensure_started_at_startup(&podman, &emitter, Some(tokens.path()))
        .await
        .unwrap();

    // The boot happened during this launch (another actor started it):
    // same boot semantics, the caller may start the switched-on pods.
    assert!(booted);
    assert_eq!(
        podman.calls(),
        vec![
            PodmanCall::ListMachines,
            PodmanCall::ListMachines,
            ssh_probe()
        ]
    );
    assert!(token_present(&tokens));
}

#[tokio::test]
async fn startup_leaves_a_running_machine_alone() {
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(true, false)])
        .ssh_output(answered());
    let (emitter, states) = recording_emitter();
    let tokens = token_dir();

    let booted = ensure_started_at_startup(&podman, &emitter, Some(tokens.path()))
        .await
        .unwrap();

    // Already running: no boot happened this launch, systemd already
    // decided which pods run, the app starts none of them (ADR 0017).
    assert!(!booted);
    assert_eq!(podman.calls(), vec![PodmanCall::ListMachines, ssh_probe()]);
    assert!(emitted(&states).is_empty());
    // No token either: a token left by a PREVIOUS launch's boot must
    // survive this observation untouched, and none must appear.
    assert!(!token_present(&tokens));
}
