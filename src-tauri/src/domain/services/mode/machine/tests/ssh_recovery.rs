use super::*;

use super::super::ssh::SSH_PROBE_ATTEMPTS;
#[tokio::test(start_paused = true)]
async fn a_running_machine_that_refuses_ssh_is_restarted_at_startup() {
    // Issue #364: gvproxy died alone, the VM still runs, and Podman
    // reads the Machine running while every command is refused.
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(true, false)])
        .ssh_output(refused())
        .ssh_output(refused())
        .ssh_output(refused())
        .stop_result(Ok(()))
        .start_result(Ok(()))
        .ssh_output(answered());
    let (emitter, states) = recording_emitter();
    let tokens = token_dir();

    let booted = ensure_started_at_startup(&podman, &emitter, Some(tokens.path()))
        .await
        .unwrap();

    // The VM booted again: the pods systemd brings back are owed their
    // boot gestures, and the token says so before anything moved.
    assert!(booted);
    assert!(token_present(&tokens));
    assert_eq!(
        podman.calls(),
        vec![
            PodmanCall::ListMachines,
            ssh_probe(),
            ssh_probe(),
            ssh_probe(),
            PodmanCall::StopDefaultMachine,
            PodmanCall::StartDefaultMachine,
            ssh_probe(),
        ]
    );
    assert_eq!(emitted(&states), vec!["stopped", "starting", "running"]);
}

#[tokio::test(start_paused = true)]
async fn a_single_refused_ssh_restarts_nothing() {
    // A Machine whose pods run is never restarted on one refusal.
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(true, false)])
        .ssh_output(refused())
        .ssh_output(answered());
    let (emitter, states) = recording_emitter();

    reconcile_for_switch(&podman, &emitter, None).await.unwrap();

    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ListMachines, ssh_probe(), ssh_probe()]
    );
    assert!(emitted(&states).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_machine_that_still_refuses_ssh_once_restarted_is_named() {
    let mut podman = ScriptedPodman::new().machines(vec![default_machine(true, false)]);
    for _ in 0..SSH_PROBE_ATTEMPTS {
        podman = podman.ssh_output(refused());
    }
    podman = podman.stop_result(Ok(())).start_result(Ok(()));
    for _ in 0..SSH_PROBE_ATTEMPTS {
        podman = podman.ssh_output(refused());
    }
    let (emitter, _states) = recording_emitter();

    let err = reconcile_for_switch(&podman, &emitter, None)
        .await
        .unwrap_err();

    assert!(matches!(err, ServiceError::MachineUnreachable(_)), "{err}");
}

#[tokio::test(start_paused = true)]
async fn a_stop_that_fails_after_taking_the_vm_down_still_restarts_it() {
    // Bench of issue #364: Podman 6.0.2 stops the VM, then fails on the
    // pid file of the gvproxy that died: `unable to clean up gvproxy`.
    let mut podman = ScriptedPodman::new().machines(vec![default_machine(true, false)]);
    for _ in 0..SSH_PROBE_ATTEMPTS {
        podman = podman.ssh_output(refused());
    }
    podman = podman
        .stop_result(Err(command_failed(
            "podman machine stop",
            "Error: unable to clean up gvproxy: looking up PID 50788: process does not exist",
        )))
        .machines(vec![default_machine(false, false)])
        .start_result(Ok(()))
        .ssh_output(answered());
    let (emitter, _states) = recording_emitter();

    let booted = ensure_started_at_startup(&podman, &emitter, None)
        .await
        .unwrap();

    assert!(booted);
    assert!(podman.calls().contains(&PodmanCall::StartDefaultMachine));
}

#[tokio::test(start_paused = true)]
async fn a_machine_that_refuses_ssh_and_cannot_be_stopped_is_named() {
    let mut podman = ScriptedPodman::new().machines(vec![default_machine(true, false)]);
    for _ in 0..SSH_PROBE_ATTEMPTS {
        podman = podman.ssh_output(refused());
    }
    podman = podman
        .stop_result(Err(command_failed("podman machine stop", "boom")))
        .machines(vec![default_machine(true, false)]);
    let (emitter, _states) = recording_emitter();

    let err = ensure_started_at_startup(&podman, &emitter, None)
        .await
        .unwrap_err();

    assert!(matches!(err, ServiceError::MachineUnreachable(_)), "{err}");
    assert!(
        !podman.calls().contains(&PodmanCall::StartDefaultMachine),
        "nothing is started over a VM that was not stopped"
    );
}
