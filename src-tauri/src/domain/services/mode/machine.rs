//! Reconciliation of the default Machine (ADR 0003).
//!
//! Fadogen drives the user's default Machine. Switching to the Container
//! mode creates the Machine when it is missing (upstream defaults, rootless,
//! no volume option) and starts it when it is stopped; a running Machine,
//! rootful included, is reused as is once its ssh answers. At app startup
//! the bar is lower: a stopped Machine is started, a missing one is NOT
//! created (creation only happens on an explicit switch) and the error
//! stays visible on the dashboard. The one Machine Fadogen ever stops is a
//! running one that refuses every ssh, to start it again (issue #364).
//!
//! A host on [`Channel::Local`] has no Machine: the Engine runs on the host
//! itself, which is always ready. Every entry point here then returns at
//! once, without a `podman machine` command and without the machine-boot
//! token, and the host's own boot, through the linger, is what brings the
//! switched-on pods back.
//!
//! Every transition this module drives is emitted as a
//! [`MACHINE_STATE_CHANGED`](events::MACHINE_STATE_CHANGED) event so the
//! dashboard can show the progress of a creation or a start while it lasts.

use serde::Serialize;

use crate::domain::services::error::{Result, ServiceError};
use crate::infra::podman::{self, Channel, DEFAULT_MACHINE_NAME, PodmanPort};
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

/// State of the default Machine as shown on the dashboard.
///
/// `Creating` is an orchestration phase, not an observation: `podman machine
/// list` only ever yields the four other states, `Creating` is emitted while
/// a switch runs `podman machine init`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum MachineState {
    Absent,
    Creating,
    Stopped,
    Starting,
    Running,
}

/// Observes the default Machine through `podman machine list`.
///
/// The Machine is identified by its name: the `Default` field of the list
/// marks the default *connection*, not the Machine (Podman reports it false
/// even for the only Machine on the host).
async fn observe(podman: &impl PodmanPort) -> podman::Result<MachineState> {
    let machines = podman.list_machines().await?;
    Ok(machines
        .iter()
        .find(|m| m.name == DEFAULT_MACHINE_NAME)
        .map_or(MachineState::Absent, |m| {
            if m.starting {
                MachineState::Starting
            } else if m.running {
                MachineState::Running
            } else {
                MachineState::Stopped
            }
        }))
}

/// Where the Engine lives, as far as readiness goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostState {
    /// The Engine runs on the host itself: there is no Machine to list,
    /// create, start or wait on, and the host is always ready.
    NoMachine,
    /// The Engine runs in the default Machine, observed in this state.
    Machine(MachineState),
}

impl HostState {
    /// Whether commands can run where the Engine lives.
    pub fn ready(self) -> bool {
        matches!(self, Self::NoMachine | Self::Machine(MachineState::Running))
    }

    /// The state of the Machine, `None` on a host that has none.
    pub fn machine(self) -> Option<MachineState> {
        match self {
            Self::NoMachine => None,
            Self::Machine(state) => Some(state),
        }
    }
}

/// Observes where the Engine lives: the default Machine through
/// [`observe`], or nothing at all on a host that runs the Engine itself.
pub async fn observe_host(podman: &impl PodmanPort) -> podman::Result<HostState> {
    match podman.channel() {
        Channel::Local => Ok(HostState::NoMachine),
        Channel::Machine => observe(podman).await.map(HostState::Machine),
    }
}

/// How long a switch waits for a Machine caught mid-transition (started or
/// created by another actor) to reach Running, and how often it looks.
const TRANSITION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
const TRANSITION_POLL: std::time::Duration = std::time::Duration::from_millis(500);

/// Brings the default Machine up for a switch to the Container mode:
/// absent → create then start, stopped → start, running → reused as is. A
/// Machine mid-transition (started by another actor) is waited on until it
/// runs: the switch probes it over ssh right after, and a half-booted VM
/// would fail those probes spuriously.
///
/// `boot_token_dir` receives the machine-boot token before any boot is
/// driven, as `ensure_started_at_startup` explains; `None` boots unprotected.
///
/// A host without a Machine is ready as it is: nothing is driven.
pub async fn reconcile_for_switch(
    podman: &impl PodmanPort,
    emitter: &EventEmitter,
    boot_token_dir: Option<&std::path::Path>,
) -> Result<()> {
    if podman.channel() == Channel::Local {
        return Ok(());
    }
    match observe(podman).await.map_err(unavailable)? {
        MachineState::Running => {
            if answers_ssh(podman).await {
                Ok(())
            } else {
                restart_unreachable(podman, emitter, boot_token_dir).await
            }
        }
        MachineState::Starting | MachineState::Creating => {
            write_boot_token(boot_token_dir);
            wait_until_running(podman, emitter, TRANSITION_TIMEOUT).await
        }
        MachineState::Stopped => {
            write_boot_token(boot_token_dir);
            start(podman, emitter).await
        }
        MachineState::Absent => {
            if let Some(reference_dir) = boot_token_dir {
                super::database::invalidate_receipts(reference_dir)?;
            }
            write_boot_token(boot_token_dir);
            emit_state(emitter, MachineState::Creating);
            if let Err(e) = podman.init_default_machine().await {
                emit_state(emitter, MachineState::Absent);
                return Err(unavailable(e));
            }
            start(podman, emitter).await
        }
    }
}

/// Persists the machine-boot token BEFORE the boot is driven, so a process
/// killed anywhere between the boot and the pod boot gestures leaves a
/// durable trace the next launch honors (issue #67). A write failure never
/// blocks the boot: the window merely stays unprotected, the pre-token
/// behavior.
fn write_boot_token(boot_token_dir: Option<&std::path::Path>) {
    if let Some(dir) = boot_token_dir
        && let Err(e) = super::markers::mark_machine_boot_pending(dir)
    {
        log::warn!("[Machine] Boot token not written, the boot proceeds unprotected: {e}");
    }
}

/// Waits for a Machine another actor left mid-transition to reach Running.
/// A transition that ends in Stopped (the other start failed) is picked up
/// with a start of our own; a vanished Machine surfaces as unavailable.
async fn wait_until_running(
    podman: &impl PodmanPort,
    emitter: &EventEmitter,
    timeout: std::time::Duration,
) -> Result<()> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match observe(podman).await.map_err(unavailable)? {
            MachineState::Running => return Ok(()),
            MachineState::Starting | MachineState::Creating => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(ServiceError::MachineUnavailable(
                        "the default Machine did not finish starting in time".into(),
                    ));
                }
                tokio::time::sleep(TRANSITION_POLL).await;
            }
            MachineState::Stopped => return start(podman, emitter).await,
            MachineState::Absent => {
                return Err(ServiceError::MachineUnavailable(
                    "the default Machine vanished while starting".into(),
                ));
            }
        }
    }
}

/// Brings the default Machine up at app startup in Container mode: stopped →
/// start; absent → [`ServiceError::MachineAbsent`] without creating anything.
///
/// Returns whether the Machine actually booted during this launch (started
/// by the app, or a transition waited on). A recreated VM boots with no
/// Quadlet files, so systemd started nothing at that boot and a plain
/// daemon-reload after the redeposit never will: starting the switched-on
/// pods then falls back to the caller, the boot semantics ADR 0017
/// delegates to systemd, exercised by the app for this one launch. `false`
/// means the Machine was already running: systemd already decided which
/// pods run, and the app starts none of them.
///
/// `boot_token_dir` receives the machine-boot token before any boot is
/// driven, the durable half of the returned flag: a kill between the boot
/// and the caller's pod boot gestures (a window spanning the whole image
/// pre-pull) would otherwise strand every enabled pod that missed its boot
/// behind a running Machine and a current applied marker, with nothing ever
/// replanning the gesture (issue #67). `None` boots unprotected.
///
/// A host without a Machine never booted anything for the app: `false`.
async fn ensure_started_at_startup(
    podman: &impl PodmanPort,
    emitter: &EventEmitter,
    boot_token_dir: Option<&std::path::Path>,
) -> Result<bool> {
    if podman.channel() == Channel::Local {
        return Ok(false);
    }
    match observe(podman).await.map_err(unavailable)? {
        // A restart boots the VM again: systemd brings the enabled pods
        // back, and the caller owes the boot gestures as after any boot.
        MachineState::Running => {
            if answers_ssh(podman).await {
                Ok(false)
            } else {
                restart_unreachable(podman, emitter, boot_token_dir)
                    .await
                    .map(|()| true)
            }
        }
        // A transition another actor started: the deposit and the pod
        // reconciliation run right after, and a half-booted VM would fail
        // their ssh spuriously with nothing retrying until the next launch.
        MachineState::Starting | MachineState::Creating => {
            write_boot_token(boot_token_dir);
            wait_until_running(podman, emitter, TRANSITION_TIMEOUT)
                .await
                .map(|()| true)
        }
        MachineState::Stopped => {
            write_boot_token(boot_token_dir);
            start(podman, emitter).await.map(|()| true)
        }
        MachineState::Absent => Err(ServiceError::MachineAbsent),
    }
}

/// Whether the launch owes the switched-on pods the boot gestures of ADR
/// 0017: the Machine booted during this launch, or a previous process wrote
/// the machine-boot token and died before the gestures ran (issue #67). An
/// unreadable token is honored as present: over-scheduling the benign
/// gestures, `start` is a no-op on a running pod and the InvocationID
/// arbitration preserves manual stops, rather than stranding a pod.
///
/// A host without a Machine owes nothing, and its token is not even read:
/// the app never starts a pod of its own at launch there.
pub async fn boot_owed_at_startup(
    podman: &impl PodmanPort,
    emitter: &EventEmitter,
    boot_token_dir: Option<&std::path::Path>,
) -> Result<bool> {
    if podman.channel() == Channel::Local {
        return Ok(false);
    }
    let owed = boot_token_dir.is_some_and(|dir| {
        super::markers::machine_boot_pending(dir).unwrap_or_else(|e| {
            log::error!("[Machine] Machine-boot token unreadable, honored as present: {e}");
            true
        })
    });
    let booted = ensure_started_at_startup(podman, emitter, boot_token_dir).await?;
    Ok(booted || owed)
}

/// How many times, and how far apart, a Machine read running is asked to
/// answer its ssh before it is called unreachable: a single refusal must
/// not restart a Machine whose pods run.
const SSH_PROBE_ATTEMPTS: u32 = 3;
const SSH_PROBE_PAUSE: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether the Machine read running answers its ssh. gvproxy carries the
/// ssh port of the VM: a gvproxy that died alone leaves the VM running,
/// Podman still reading the Machine `running`, and every command refused,
/// the pods' published ports with them (issue #364).
async fn answers_ssh(podman: &impl PodmanPort) -> bool {
    for attempt in 1..=SSH_PROBE_ATTEMPTS {
        match podman.ssh(&["true"], None).await {
            Ok(output) if output.success() => return true,
            Ok(output) => log::warn!(
                "[Machine] The running Machine refused ssh ({attempt}/{SSH_PROBE_ATTEMPTS}): {}",
                output.stderr.trim()
            ),
            Err(e) => log::warn!(
                "[Machine] The running Machine refused ssh ({attempt}/{SSH_PROBE_ATTEMPTS}): {e}"
            ),
        }
        if attempt < SSH_PROBE_ATTEMPTS {
            tokio::time::sleep(SSH_PROBE_PAUSE).await;
        }
    }
    false
}

/// Brings back a Machine read running that refuses its ssh: nothing can
/// reach it any more, its pods included, so it is stopped, which takes its
/// VM down, then started like any stopped Machine, which first stops the
/// gvproxy a dead VM leaves behind. A Machine that still refuses its ssh
/// once started again is named, never mistaken for a ready one.
async fn restart_unreachable(
    podman: &impl PodmanPort,
    emitter: &EventEmitter,
    boot_token_dir: Option<&std::path::Path>,
) -> Result<()> {
    log::warn!("[Machine] The default Machine reads running but refuses ssh: restarting it");
    write_boot_token(boot_token_dir);
    if let Err(e) = podman.stop_default_machine().await {
        // The stop can take the VM down and still fail on what it cleans
        // up after it, gvproxy first: a Machine read stopped is what the
        // restart needs, whatever the command answered.
        if observe(podman).await.map_err(unavailable)? != MachineState::Stopped {
            return Err(ServiceError::MachineUnreachable(format!(
                "it could not be stopped to be started again: {e}"
            )));
        }
        log::warn!("[Machine] The stop failed but the Machine reads stopped, starting it: {e}");
    }
    emit_state(emitter, MachineState::Stopped);
    start(podman, emitter).await?;
    if answers_ssh(podman).await {
        Ok(())
    } else {
        Err(ServiceError::MachineUnreachable(
            "it still refuses ssh once started again".into(),
        ))
    }
}

/// Starts the default Machine, bracketing the wait with state events. On
/// failure the last steady state (stopped) is emitted so the dashboard never
/// stays stuck on a transition.
async fn start(podman: &impl PodmanPort, emitter: &EventEmitter) -> Result<()> {
    emit_state(emitter, MachineState::Starting);
    match podman.start_default_machine().await {
        Ok(()) => {
            emit_state(emitter, MachineState::Running);
            Ok(())
        }
        Err(e) => {
            emit_state(emitter, MachineState::Stopped);
            Err(match e {
                // The port bounds the start: a VM that never answers its
                // ssh is one the developer has to recreate, which says so.
                podman::PodmanError::Timeout { .. } => ServiceError::MachineStartTimedOut,
                e => unavailable(e),
            })
        }
    }
}

fn emit_state(emitter: &EventEmitter, state: MachineState) {
    emitter.emit_serialized(
        events::MACHINE_STATE_CHANGED,
        &typed_events::MachineStateChanged { state },
    );
}

/// A failure of the Podman boundary itself, as opposed to the outcome of a
/// command that ran inside the Machine.
pub(super) fn unavailable(e: podman::PodmanError) -> ServiceError {
    ServiceError::MachineUnavailable(e.to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman, command_failed};
    use crate::infra::podman::{Channel, Machine};

    fn machine(name: &str, running: bool, starting: bool) -> Machine {
        Machine {
            name: name.into(),
            running,
            starting,
        }
    }

    fn default_machine(running: bool, starting: bool) -> Machine {
        machine(DEFAULT_MACHINE_NAME, running, starting)
    }

    /// Event emitter that records the machine states it emits.
    fn recording_emitter() -> (EventEmitter, Arc<Mutex<Vec<serde_json::Value>>>) {
        let states = Arc::new(Mutex::new(Vec::new()));
        let sink = states.clone();
        let emitter: EventEmitter = Arc::new(move |event: &str, payload: serde_json::Value| {
            assert_eq!(event, events::MACHINE_STATE_CHANGED);
            sink.lock().unwrap().push(payload["state"].clone());
        });
        (emitter, states)
    }

    fn emitted(states: &Arc<Mutex<Vec<serde_json::Value>>>) -> Vec<String> {
        states
            .lock()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect()
    }

    /// A host dir for the machine-boot token, plus its probe.
    fn token_dir() -> tempfile::TempDir {
        tempfile::tempdir().expect("temp dir")
    }

    fn token_present(dir: &tempfile::TempDir) -> bool {
        super::super::markers::machine_boot_pending(dir.path()).unwrap()
    }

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

    fn answered() -> crate::infra::podman::CommandOutput {
        crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
        }
    }

    /// What `podman machine ssh` answers when gvproxy, which carries the
    /// ssh port, is gone (bench of issue #235).
    fn refused() -> crate::infra::podman::CommandOutput {
        crate::infra::podman::CommandOutput {
            code: Some(255),
            stdout: String::new(),
            stderr: "ssh: connect to host localhost port 55261: Connection refused".into(),
        }
    }

    fn ssh_probe() -> PodmanCall {
        PodmanCall::ssh(&["true"])
    }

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

    #[tokio::test]
    async fn switch_waits_for_a_machine_already_coming_up() {
        // A half-booted Machine would fail the switch's ssh probes
        // spuriously: the reconcile polls until it runs, starting nothing.
        let podman = ScriptedPodman::new()
            .machines(vec![default_machine(false, true)])
            .machines(vec![default_machine(true, false)]);
        let (emitter, states) = recording_emitter();
        let tokens = token_dir();

        reconcile_for_switch(&podman, &emitter, Some(tokens.path()))
            .await
            .unwrap();

        assert_eq!(
            podman.calls(),
            vec![PodmanCall::ListMachines, PodmanCall::ListMachines]
        );
        assert!(emitted(&states).is_empty());
        // The boot happened during this switch, even if another actor
        // started it: the gestures are owed until they run.
        assert!(token_present(&tokens));
    }

    #[tokio::test]
    async fn the_wait_times_out_when_the_machine_never_runs() {
        let podman = ScriptedPodman::new().machines(vec![default_machine(false, true)]);
        let (emitter, _states) = recording_emitter();

        let err = wait_until_running(&podman, &emitter, std::time::Duration::ZERO)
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
        assert!(!emitted(&states).is_empty());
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
            .machines(vec![default_machine(true, false)]);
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
            vec![PodmanCall::ListMachines, PodmanCall::ListMachines]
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
        super::super::markers::mark_machine_boot_pending(tokens.path()).unwrap();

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
        super::super::markers::mark_machine_boot_pending(tokens.path()).unwrap();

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
    #[tokio::test(start_paused = true)]
    async fn a_running_state_observed_after_the_deadline_cannot_rescue_the_wait() {
        let podman = ScriptedPodman::new()
            .machines(vec![default_machine(false,true)])
            .machines(vec![default_machine(true,false)]);
        let (emitter,_)=recording_emitter();
        let start=tokio::time::Instant::now();
        let budget=std::time::Duration::from_millis(100);
        let result=wait_until_running(&podman,&emitter,budget).await;
        assert!(matches!(result,Err(ServiceError::MachineUnavailable(_))));
        assert_eq!(start.elapsed(),budget);
        assert_eq!(podman.calls(),[PodmanCall::ListMachines]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_machine_started_elsewhere_must_answer_before_deposit() {
        let podman=ScriptedPodman::new()
            .machines(vec![default_machine(false,true)])
            .machines(vec![default_machine(true,false)])
            .ssh_output(refused())
            .ssh_output(refused())
            .ssh_output(refused());
        let (emitter,_)=recording_emitter();
        let tokens=token_dir();
        let result=reconcile_for_switch(&podman,&emitter,Some(tokens.path())).await;
        assert!(matches!(result,Err(ServiceError::MachineUnreachable(_))));
        assert!(token_present(&tokens));
        assert_eq!(podman.calls(),[PodmanCall::ListMachines,PodmanCall::ListMachines,ssh_probe(),ssh_probe(),ssh_probe()]);
    }
}
