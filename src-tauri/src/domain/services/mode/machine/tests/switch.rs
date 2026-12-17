use super::*;

#[tokio::test]
async fn observes_the_default_machine_by_name_not_by_default_flag() {
    for (running, starting, expected) in [
        (false, false, MachineState::Stopped),
        (true, false, MachineState::Running),
        (false, true, MachineState::Starting),
    ] {
        let podman = ScriptedPodman::new().machines(vec![default_machine(running, starting)]);
        assert_eq!(observe(&podman).await.unwrap(), expected);
    }

    let podman = ScriptedPodman::new().machines(vec![]);
    assert_eq!(observe(&podman).await.unwrap(), MachineState::Absent);

    // A Machine with another name is not the one Fadogen drives.
    let podman = ScriptedPodman::new().machines(vec![machine("my-custom-vm", true, false)]);
    assert_eq!(observe(&podman).await.unwrap(), MachineState::Absent);
}

#[tokio::test]
async fn switch_creates_then_starts_an_absent_machine() {
    let podman = ScriptedPodman::new()
        .machines(vec![])
        .init_result(Ok(()))
        .start_result(Ok(()));
    let (emitter, states) = recording_emitter();
    let tokens = token_dir();

    reconcile_for_switch(&podman, &emitter, Some(tokens.path()))
        .await
        .unwrap();

    assert_eq!(
        podman.calls(),
        vec![
            PodmanCall::ListMachines,
            PodmanCall::InitDefaultMachine,
            PodmanCall::StartDefaultMachine,
        ]
    );
    assert_eq!(emitted(&states), vec!["creating", "starting", "running"]);
    // The created Machine boots with no Quadlet files: the switch's
    // start gestures are owed until they run, a kill before them must
    // leave the token for the next launch (issue #67).
    assert!(token_present(&tokens));
}

#[tokio::test]
async fn switch_starts_a_stopped_machine() {
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(false, false)])
        .start_result(Ok(()));
    let (emitter, states) = recording_emitter();
    let tokens = token_dir();

    reconcile_for_switch(&podman, &emitter, Some(tokens.path()))
        .await
        .unwrap();

    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ListMachines, PodmanCall::StartDefaultMachine]
    );
    assert_eq!(emitted(&states), vec!["starting", "running"]);
    assert!(token_present(&tokens));
}

#[tokio::test]
async fn switch_reuses_a_running_machine_as_is() {
    // Rootful included: the list does not expose rootfulness and the
    // reconciliation never inspects it, a running Machine is reused as is.
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(true, false)])
        .ssh_output(answered());
    let (emitter, states) = recording_emitter();
    let tokens = token_dir();

    reconcile_for_switch(&podman, &emitter, Some(tokens.path()))
        .await
        .unwrap();

    // Its ssh answers: nothing more is asked of it.
    assert_eq!(podman.calls(), vec![PodmanCall::ListMachines, ssh_probe()]);
    assert!(emitted(&states).is_empty());
    // No boot happened: nothing is owed, no token is written.
    assert!(!token_present(&tokens));
}

#[tokio::test]
async fn switch_waits_for_a_machine_already_coming_up() {
    // A half-booted Machine would fail the switch's ssh probes
    // spuriously: the reconcile polls until it runs, starting nothing.
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(false, true)])
        .machines(vec![default_machine(true, false)])
        .ssh_output(answered());
    let (emitter, states) = recording_emitter();
    let tokens = token_dir();

    reconcile_for_switch(&podman, &emitter, Some(tokens.path()))
        .await
        .unwrap();

    assert_eq!(
        podman.calls(),
        vec![
            PodmanCall::ListMachines,
            PodmanCall::ListMachines,
            ssh_probe()
        ]
    );
    assert!(emitted(&states).is_empty());
    // The boot happened during this switch, even if another actor
    // started it: the gestures are owed until they run.
    assert!(token_present(&tokens));
}

#[tokio::test(start_paused = true)]
async fn the_wait_times_out_when_the_machine_never_runs() {
    let podman = ScriptedPodman::new().machines(vec![default_machine(false, true)]);
    let (emitter, _states) = recording_emitter();

    let err = wait_until_running(&podman, &emitter, std::time::Duration::from_millis(500))
        .await
        .expect_err("a machine stuck in transition times out");
    assert!(matches!(err, ServiceError::MachineUnavailable(d) if d.contains("in time")));
}

#[tokio::test]
async fn the_wait_picks_up_a_start_that_failed_elsewhere() {
    // The other actor's transition ended in Stopped: the wait starts the
    // Machine itself instead of spinning.
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(false, false)])
        .start_result(Ok(()));
    let (emitter, states) = recording_emitter();

    wait_until_running(&podman, &emitter, std::time::Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ListMachines, PodmanCall::StartDefaultMachine]
    );
    assert_eq!(emitted(&states), ["starting", "running"]);
}

#[tokio::test]
async fn switch_surfaces_an_init_failure_and_settles_back_on_absent() {
    let podman = ScriptedPodman::new()
        .machines(vec![])
        .init_result(Err(command_failed("machine init", "no disk space")));
    let (emitter, states) = recording_emitter();
    let tokens = token_dir();

    let err = reconcile_for_switch(&podman, &emitter, Some(tokens.path()))
        .await
        .expect_err("init failure surfaces");

    assert!(matches!(err, ServiceError::MachineUnavailable(d) if d.contains("no disk space")));
    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ListMachines, PodmanCall::InitDefaultMachine]
    );
    assert_eq!(emitted(&states), vec!["creating", "absent"]);
}

#[tokio::test]
async fn switch_surfaces_a_start_failure_and_settles_back_on_stopped() {
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(false, false)])
        .start_result(Err(command_failed("machine start", "qemu died")));
    let (emitter, states) = recording_emitter();
    let tokens = token_dir();

    let err = reconcile_for_switch(&podman, &emitter, Some(tokens.path()))
        .await
        .expect_err("start failure surfaces");

    assert!(matches!(err, ServiceError::MachineUnavailable(d) if d.contains("qemu died")));
    assert_eq!(emitted(&states), vec!["starting", "stopped"]);
    // Written BEFORE the start: a kill during the boot itself must
    // already leave the durable trace (issue #67). A start that failed
    // outright leaves a benign stale token behind.
    assert!(token_present(&tokens));
}

#[tokio::test]
async fn switch_surfaces_a_list_failure() {
    let podman = ScriptedPodman::new()
        .machines_result(Err(command_failed("machine list", "cannot connect")));
    let (emitter, states) = recording_emitter();
    let tokens = token_dir();

    let err = reconcile_for_switch(&podman, &emitter, Some(tokens.path()))
        .await
        .expect_err("list failure surfaces");

    assert!(matches!(err, ServiceError::MachineUnavailable(d) if d.contains("cannot connect")));
    assert!(emitted(&states).is_empty());
    // The observation failed before any boot decision: nothing owed.
    assert!(!token_present(&tokens));
}

#[tokio::test(start_paused = true)]
async fn a_running_state_observed_after_the_deadline_cannot_rescue_the_wait() {
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(false, true)])
        .machines(vec![default_machine(true, false)]);
    let (emitter, _) = recording_emitter();
    let start = tokio::time::Instant::now();
    let budget = std::time::Duration::from_millis(100);
    let result = wait_until_running(&podman, &emitter, budget).await;
    assert!(matches!(result, Err(ServiceError::MachineUnavailable(_))));
    assert_eq!(start.elapsed(), budget);
    assert_eq!(podman.calls(), [PodmanCall::ListMachines]);
}

#[tokio::test(start_paused = true)]
async fn a_machine_started_elsewhere_must_answer_before_deposit() {
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(false, true)])
        .machines(vec![default_machine(true, false)])
        .ssh_output(refused())
        .ssh_output(refused())
        .ssh_output(refused());
    let (emitter, _) = recording_emitter();
    let tokens = token_dir();
    let result = reconcile_for_switch(&podman, &emitter, Some(tokens.path())).await;
    assert!(matches!(result, Err(ServiceError::MachineUnreachable(_))));
    assert!(token_present(&tokens));
    assert_eq!(
        podman.calls(),
        [
            PodmanCall::ListMachines,
            PodmanCall::ListMachines,
            ssh_probe(),
            ssh_probe(),
            ssh_probe()
        ]
    );
}
