//! PID file management for process lifecycle tracking.
//!
//! Handles writing/reading PID files and cleaning up orphan processes
//! that may remain after an unclean app shutdown (e.g., Cmd+Q on macOS).

use crate::infra::error::Result;
use crate::infra::paths;
use log::{debug, info};
use std::fs;
use sysinfo::{Pid, ProcessesToUpdate, System};

/// Writes a PID to a file.
pub fn write_pid_file(name: &str, pid: u32) -> Result<()> {
    let pids_dir = paths::pids_dir()?;
    fs::create_dir_all(&pids_dir)?;
    fs::write(pids_dir.join(format!("{}.pid", name)), pid.to_string())?;
    debug!("[PID] Wrote {}.pid with PID {}", name, pid);
    Ok(())
}

/// Removes a PID file.
pub fn remove_pid_file(name: &str) -> Result<()> {
    let pid_path = paths::pids_dir()?.join(format!("{}.pid", name));
    if pid_path.exists() {
        fs::remove_file(&pid_path)?;
        debug!("[PID] Removed {}.pid", name);
    }
    Ok(())
}

/// Reads a PID from file. Returns None if file doesn't exist or is invalid.
pub fn read_pid_file(name: &str) -> Option<u32> {
    let pid_path = paths::pids_dir().ok()?.join(format!("{}.pid", name));
    fs::read_to_string(&pid_path).ok()?.trim().parse().ok()
}

/// Lists all PID file names (without .pid extension).
fn list_pid_files() -> Vec<String> {
    let pids_dir = match paths::pids_dir() {
        Ok(dir) if dir.exists() => dir,
        _ => return vec![],
    };

    fs::read_dir(&pids_dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().to_string_lossy().into_owned();
            name.strip_suffix(".pid").map(String::from)
        })
        .collect()
}

/// Checks if a process with the given PID matches the expected executable name.
fn is_process_matching(sys: &System, pid: u32, expected_exe: &str) -> bool {
    sys.process(Pid::from_u32(pid))
        .map(|p| {
            p.name()
                .to_string_lossy()
                .to_lowercase()
                .contains(expected_exe)
        })
        .unwrap_or(false)
}

#[cfg(unix)]
pub(crate) fn positive_pid(pid: u32) -> Option<nix::unistd::Pid> {
    i32::try_from(pid)
        .ok()
        .filter(|&value| value > 0)
        .map(nix::unistd::Pid::from_raw)
}

#[cfg(unix)]
pub(crate) fn process_exists(pid: u32) -> bool {
    positive_pid(pid).is_some_and(|pid| nix::sys::signal::kill(pid, None).is_ok())
}

#[cfg(unix)]
#[test]
fn only_positive_process_ids_are_signal_targets() {
    assert_eq!(positive_pid(0), None);
    assert_eq!(positive_pid(u32::MAX), None);
    assert_eq!(positive_pid(42).unwrap().as_raw(), 42);
    assert!(process_exists(std::process::id()));
}

/// Terminates a process gracefully: SIGTERM, then polls until exit or timeout,
/// then escalates to SIGKILL.
///
/// `is_alive` is called to check if the process is still running. Returns `true`
/// if the process is still alive. For `Child`-based callers, use `child.try_wait()`.
/// For PID-based callers use `process_exists`.
pub fn terminate_process(pid: u32, timeout: std::time::Duration, is_alive: impl FnMut() -> bool) {
    #[cfg(unix)]
    {
        use nix::sys::signal::{Signal, kill};

        let mut is_alive = is_alive;
        let Some(target) = positive_pid(pid) else {
            debug!("[PID] Invalid PID {pid}, skipping");
            return;
        };

        if let Err(error) = kill(target, Signal::SIGTERM) {
            debug!("[PID] SIGTERM failed for PID {pid}: {error}");
            return;
        }

        let deadline = std::time::Instant::now() + timeout;
        loop {
            if !is_alive() {
                return;
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }

        info!(
            "[PID] PID {} did not exit after SIGTERM, sending SIGKILL",
            pid
        );
        let _ = kill(target, Signal::SIGKILL);
    }

    #[cfg(windows)]
    {
        let _ = (timeout, is_alive);
        kill_process_tree_windows(pid);
    }
}

/// Kills a process by PID without a `Child` handle (for orphan cleanup).
pub fn kill_process(pid: u32) {
    terminate_process(pid, std::time::Duration::from_secs(5), move || {
        #[cfg(unix)]
        {
            process_exists(pid)
        }
        #[cfg(windows)]
        {
            true
        }
    });
}

/// Kills a process and all its children using sysinfo instead of spawning
/// taskkill.exe. This avoids 0xc0000142 errors during Windows shutdown
/// when DLLs are already unloaded and new processes cannot be created.
#[cfg(windows)]
pub fn kill_process_tree_windows(root_pid: u32) {
    /// Maximum recursion depth to prevent runaway traversal on cyclic process trees.
    const MAX_DEPTH: u8 = 10;

    fn collect_descendants(sys: &System, parent: Pid, result: &mut Vec<Pid>, depth: u8) {
        if depth >= MAX_DEPTH {
            return;
        }
        for (pid, process) in sys.processes() {
            if process.parent() == Some(parent) {
                collect_descendants(sys, *pid, result, depth + 1);
                result.push(*pid);
            }
        }
    }

    let target = Pid::from_u32(root_pid);
    let mut sys = match System::new() {
        Ok(sys) => sys,
        Err(e) => {
            log::warn!("[PID] Process tree of {root_pid} not killed, no process table: {e}");
            return;
        }
    };
    sys.refresh_processes(ProcessesToUpdate::All, true);

    let mut pids_to_kill = Vec::new();
    collect_descendants(&sys, target, &mut pids_to_kill, 0);
    pids_to_kill.push(target);

    for pid in &pids_to_kill {
        if let Some(process) = sys.process(*pid) {
            process.kill();
        }
    }
}

/// Cleans up orphan processes from previous app sessions.
/// PID files are only removed once the process is confirmed dead.
///
/// `resolve_exe` maps a PID-file name to the executable name expected for that
/// process. It is injected by the caller (the domain knows service-to-binary
/// names) so this infra layer stays free of any domain dependency.
pub fn cleanup_orphan_processes(resolve_exe: impl Fn(&str) -> &str) -> Result<Vec<String>> {
    let pid_files = list_pid_files();
    if pid_files.is_empty() {
        return Ok(vec![]);
    }

    let mut sys = System::new().map_err(std::io::Error::other)?;
    let mut cleaned = vec![];

    for name in pid_files {
        if let Some(pid) = read_pid_file(&name) {
            let expected_exe = resolve_exe(&name);
            sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);

            if is_process_matching(&sys, pid, expected_exe) {
                info!(
                    "[PID] Found orphan process: {} (PID {}), killing...",
                    name, pid
                );
                kill_process(pid);
                cleaned.push(format!("{} (PID {})", name, pid));

                sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
                if !is_process_matching(&sys, pid, expected_exe) {
                    let _ = remove_pid_file(&name);
                } else {
                    debug!("[PID] Process {} still alive, keeping PID file", name);
                }
            } else {
                debug!("[PID] Stale PID file: {} (PID {} not running)", name, pid);
                let _ = remove_pid_file(&name);
            }
        } else {
            let _ = remove_pid_file(&name);
        }
    }

    Ok(cleaned)
}
