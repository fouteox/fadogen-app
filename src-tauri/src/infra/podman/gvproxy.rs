//! The gvproxy a killed VM leaves behind on macOS.
//!
//! Podman starts gvproxy next to the VM process, krunkit under libkrun and
//! vfkit under applehv, as its sibling and not its child: both are handed
//! to launchd once the command that started them returns. A VM process
//! that dies alone, killed or crashed, leaves gvproxy running, and still
//! holding the ports it publishes on the host loopback, the pods' ones and
//! the Machine's ssh port. Podman 6.0.2 frees none of them: `machine stop`
//! of a Machine read stopped answers success and leaves gvproxy alive, and
//! the next `machine start` boots a VM whose pods cannot publish their
//! ports, `bind: address already in use` (bench of issue #235).
//!
//! Before starting a stopped Machine, the gvproxy its pid file names is
//! stopped, once its command line proves it is the gvproxy of that very
//! Machine.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use super::DEFAULT_MACHINE_NAME;

/// Podman's runtime directory on macOS, where the pid file and the sockets
/// of the default Machine live: `$TMPDIR/podman`. The app hands Podman its
/// own environment, so both read the same `TMPDIR`.
fn runtime_dir() -> PathBuf {
    std::env::temp_dir().join("podman")
}

/// The socket gvproxy listens on for the VM of the default Machine, which
/// its command line names.
fn machine_socket(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(format!("{DEFAULT_MACHINE_NAME}-gvproxy.sock"))
}

/// Whether `command` is the command line of the gvproxy serving the VM
/// whose socket is `socket`: its program is gvproxy, and one of its
/// arguments names that socket. Anything else is not this module's to stop,
/// a pid reused by another process included.
fn serves_machine(command: &[OsString], socket: &Path) -> bool {
    let Some(program) = command.first() else {
        return false;
    };
    let is_gvproxy = Path::new(program)
        .file_name()
        .is_some_and(|name| name == "gvproxy");
    let socket = socket.to_string_lossy();
    is_gvproxy
        && command[1..]
            .iter()
            .any(|argument| argument.to_string_lossy().ends_with(socket.as_ref()))
}

/// The pid in a gvproxy pid file, `None` when there is no readable one.
fn read_pid(pid_file: &Path) -> Option<u32> {
    std::fs::read_to_string(pid_file).ok()?.trim().parse().ok()
}

/// Stops the gvproxy the default Machine left behind, if one still runs.
/// Called only on a Machine read stopped, whose gvproxy has nothing left
/// to serve. Answers the pid it stopped.
///
/// A pid file that names no process at all, left by a gvproxy that died
/// alone, is removed: `machine stop` of Podman 6.0.2 fails with `unable to
/// clean up gvproxy: looking up PID …: process does not exist` on it
/// (bench of issue #364).
pub fn stop_orphan() -> Option<u32> {
    let runtime_dir = runtime_dir();
    let pid_file = runtime_dir.join("gvproxy.pid");
    let pid = read_pid(&pid_file)?;
    let mut system = match System::new() {
        Ok(system) => system,
        Err(e) => {
            log::warn!("[Machine] gvproxy {pid} not inspected, no process table: {e}");
            return None;
        }
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let Some(process) = system.process(Pid::from_u32(pid)) else {
        log::warn!("[Machine] The gvproxy pid file names {pid}, which no longer runs: removing it");
        if let Err(e) = std::fs::remove_file(&pid_file) {
            log::warn!("[Machine] Stale gvproxy pid file not removed: {e}");
        }
        return None;
    };
    let command = process.cmd().to_vec();
    if !serves_machine(&command, &machine_socket(&runtime_dir)) {
        return None;
    }
    log::warn!(
        "[Machine] gvproxy {pid} outlived the VM of the stopped Machine and still holds its ports, stopping it"
    );
    crate::infra::pid::kill_process(pid);
    Some(pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    const SOCKET: &str = "/tmp/fmb.DimX/podman/podman-machine-default-gvproxy.sock";

    #[test]
    fn only_the_gvproxy_of_the_machine_is_recognized() {
        let socket = Path::new(SOCKET);
        let gvproxy = command(&[
            "/opt/podman/bin/gvproxy",
            "-mtu",
            "1500",
            "-ssh-port",
            "51840",
            "-listen-vfkit",
            &format!("unixgram://{SOCKET}"),
        ]);
        assert!(serves_machine(&gvproxy, socket));

        // The VM names the same socket, and is not gvproxy.
        let krunkit = command(&["/opt/podman/bin/krunkit", "--device", SOCKET]);
        assert!(!serves_machine(&krunkit, socket));

        // The gvproxy of another Machine.
        let other = command(&[
            "/opt/podman/bin/gvproxy",
            "-listen-vfkit",
            "unixgram:///tmp/podman/other-gvproxy.sock",
        ]);
        assert!(!serves_machine(&other, socket));

        assert!(!serves_machine(&[], socket));
    }

    #[test]
    fn the_machine_socket_is_named_after_the_default_machine() {
        assert_eq!(
            machine_socket(Path::new("/tmp/fmb.DimX/podman")),
            Path::new(SOCKET)
        );
    }
}
