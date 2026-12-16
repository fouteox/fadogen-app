use super::*;

#[tokio::test]
async fn a_local_host_is_always_ready_and_never_lists_machines() {
    // Nothing is scripted: a `podman machine list` would panic.
    let podman = ScriptedPodman::on(Channel::Local);

    let host = observe_host(&podman).await.unwrap();

    assert_eq!(host, HostState::NoMachine);
    assert!(host.ready());
    assert_eq!(host.machine(), None);
    assert!(podman.calls().is_empty());
}

#[tokio::test]
async fn a_machine_host_is_ready_only_once_its_machine_runs() {
    for (running, ready) in [(true, true), (false, false)] {
        let podman = ScriptedPodman::new().machines(vec![default_machine(running, false)]);

        let host = observe_host(&podman).await.unwrap();

        assert_eq!(host.ready(), ready);
        assert!(host.machine().is_some());
        assert_eq!(podman.calls(), vec![PodmanCall::ListMachines]);
    }
}

#[tokio::test]
async fn switch_drives_no_machine_on_a_local_host() {
    let podman = ScriptedPodman::on(Channel::Local);
    let (emitter, states) = recording_emitter();
    let tokens = token_dir();

    reconcile_for_switch(&podman, &emitter, Some(tokens.path()))
        .await
        .unwrap();

    assert!(podman.calls().is_empty());
    assert!(emitted(&states).is_empty());
    assert!(!token_present(&tokens));
}

#[tokio::test]
async fn startup_drives_no_machine_on_a_local_host() {
    let podman = ScriptedPodman::on(Channel::Local);
    let (emitter, states) = recording_emitter();
    let tokens = token_dir();

    let booted = ensure_started_at_startup(&podman, &emitter, Some(tokens.path()))
        .await
        .unwrap();

    // The host's own boot, through the linger, brought the switched-on
    // pods back: the app owes them nothing.
    assert!(!booted);
    assert!(podman.calls().is_empty());
    assert!(emitted(&states).is_empty());
    assert!(!token_present(&tokens));
}

#[tokio::test]
async fn a_local_host_never_owes_a_boot_even_with_a_token_left_behind() {
    let podman = ScriptedPodman::on(Channel::Local);
    let (emitter, _states) = recording_emitter();
    let tokens = token_dir();
    super::super::super::markers::mark_machine_boot_pending(tokens.path()).unwrap();

    let owed = boot_owed_at_startup(&podman, &emitter, Some(tokens.path()))
        .await
        .unwrap();

    assert!(!owed);
    assert!(podman.calls().is_empty());
}

#[tokio::test]
async fn a_running_machine_still_owes_the_boot_a_token_records() {
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(true, false)])
        .ssh_output(answered());
    let (emitter, _states) = recording_emitter();
    let tokens = token_dir();
    super::super::super::markers::mark_machine_boot_pending(tokens.path()).unwrap();

    let owed = boot_owed_at_startup(&podman, &emitter, Some(tokens.path()))
        .await
        .unwrap();

    assert!(owed);
    assert_eq!(podman.calls(), vec![PodmanCall::ListMachines, ssh_probe()]);
}

#[tokio::test]
async fn a_running_machine_without_a_token_owes_nothing() {
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(true, false)])
        .ssh_output(answered());
    let (emitter, _states) = recording_emitter();
    let tokens = token_dir();

    let owed = boot_owed_at_startup(&podman, &emitter, Some(tokens.path()))
        .await
        .unwrap();

    assert!(!owed);
}

#[tokio::test]
async fn a_boot_without_a_token_dir_stays_unprotected_but_boots() {
    // The reference dir can be unresolvable at startup: the boot must
    // not be blocked by the token layer, the window merely stays open,
    // the pre-token behavior.
    let podman = ScriptedPodman::new()
        .machines(vec![default_machine(false, false)])
        .start_result(Ok(()));
    let (emitter, _states) = recording_emitter();

    let booted = ensure_started_at_startup(&podman, &emitter, None)
        .await
        .unwrap();

    assert!(booted);
    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ListMachines, PodmanCall::StartDefaultMachine]
    );
}
