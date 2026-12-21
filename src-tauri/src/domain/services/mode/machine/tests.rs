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

mod host;
mod ssh_recovery;
mod startup;
mod switch;
