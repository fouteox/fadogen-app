//! PID file management for process lifecycle tracking.
//!
//! Handles writing/reading PID files and cleaning up orphan processes
//! that may remain after an unclean app shutdown (e.g., Cmd+Q on macOS).

use crate::domain::services::core::ServiceId;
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

/// Determines the expected executable name pattern for a PID file name.
fn expected_exe_pattern(pid_name: &str) -> &str {
    let base_name = pid_name.split('-').next().unwrap_or(pid_name);

    // Check if it's a known ServiceId first
    if let Ok(service_id) = base_name.parse::<ServiceId>() {
        return service_id.expected_exe();
    }

    match base_name {
        "php" => "php",
        "mariadb" => "mariadbd",
        "mysql" => "mysqld",
        "postgresql" => "postgres",
        "redis" => "redis-server",
        "valkey" => "valkey-server",
        "cloudflared" => "cloudflared",
        _ => pid_name,
    }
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

/// Terminates a process gracefully: SIGTERM, then polls until exit or timeout,
/// then escalates to SIGKILL.
///
/// `is_alive` is called to check if the process is still running. Returns `true`
/// if the process is still alive. For `Child`-based callers, use `child.try_wait()`.
/// For PID-based callers (orphan cleanup), use `libc::kill(pid, 0)`.
pub fn terminate_process(pid: u32, timeout: std::time::Duration, is_alive: impl FnMut() -> bool) {
    #[cfg(unix)]
    {
        let mut is_alive = is_alive;
        let pid_i32 = match i32::try_from(pid) {
            Ok(p) => p,
            Err(_) => {
                debug!("[PID] PID {} overflows i32, skipping", pid);
                return;
            }
        };

        // SAFETY: libc::kill with SIGTERM is a standard POSIX signal delivery.
        unsafe {
            if libc::kill(pid_i32, libc::SIGTERM) != 0 {
                debug!(
                    "[PID] SIGTERM failed for PID {}: {}",
                    pid,
                    std::io::Error::last_os_error()
                );
                return;
            }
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
        // SAFETY: SIGKILL is a standard POSIX signal.
        unsafe {
            libc::kill(pid_i32, libc::SIGKILL);
        }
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
            // SAFETY: libc::kill with signal 0 checks if the process exists.
            let Ok(pid_i32) = i32::try_from(pid) else {
                return false;
            };
            unsafe { libc::kill(pid_i32, 0) == 0 }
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
    let mut sys = System::new();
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
pub fn cleanup_orphan_processes() -> Result<Vec<String>> {
    let pid_files = list_pid_files();
    if pid_files.is_empty() {
        return Ok(vec![]);
    }

    let mut sys = System::new();
    let mut cleaned = vec![];

    for name in pid_files {
        if let Some(pid) = read_pid_file(&name) {
            let expected_exe = expected_exe_pattern(&name);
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
