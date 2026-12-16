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

mod ssh;
use ssh::{answers_ssh, require_ssh, restart_unreachable};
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
    bring_up(podman, emitter, boot_token_dir, Trigger::Switch)
        .await
        .map(|_| ())
}

enum Trigger {
    Startup,
    Switch,
}

/// Returns whether this launch participated in a boot.
async fn bring_up(
    podman: &impl PodmanPort,
    emitter: &EventEmitter,
    boot_token_dir: Option<&std::path::Path>,
    trigger: Trigger,
) -> Result<bool> {
    if podman.channel() == Channel::Local {
        return Ok(false);
    }
    match observe(podman).await.map_err(unavailable)? {
        // A restart boots the VM again: systemd brings the enabled pods
        // back, and the caller owes the boot gestures as after any boot.
        MachineState::Running => {
            if answers_ssh(podman).await {
                return Ok(false);
            }
            restart_unreachable(podman, emitter, boot_token_dir).await?;
        }
        MachineState::Starting | MachineState::Creating => {
            write_boot_token(boot_token_dir);
            wait_until_running(podman, emitter, TRANSITION_TIMEOUT).await?;
        }
        MachineState::Stopped => {
            write_boot_token(boot_token_dir);
            start(podman, emitter).await?;
        }

        MachineState::Absent if matches!(trigger, Trigger::Startup) => {
            return Err(ServiceError::MachineAbsent);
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
            start(podman, emitter).await?;
        }
    }

    Ok(true)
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
    use tokio::time::{Instant, sleep_until, timeout_at};
    let deadline = Instant::now() + timeout;
    let timed_out = || {
        ServiceError::MachineUnavailable(
            "the default Machine did not finish starting in time".into(),
        )
    };
    while Instant::now() < deadline {
        let state = timeout_at(deadline, observe(podman))
            .await
            .map_err(|_| timed_out())?
            .map_err(unavailable)?;
        match state {
            MachineState::Running => return require_ssh(podman).await,
            MachineState::Starting | MachineState::Creating => {
                sleep_until(deadline.min(Instant::now() + TRANSITION_POLL)).await;
            }
            MachineState::Stopped => return start(podman, emitter).await,
            MachineState::Absent => {
                return Err(ServiceError::MachineUnavailable(
                    "the default Machine vanished while starting".into(),
                ));
            }
        }
    }

    Err(timed_out())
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
    bring_up(podman, emitter, boot_token_dir, Trigger::Startup).await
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
mod tests;
