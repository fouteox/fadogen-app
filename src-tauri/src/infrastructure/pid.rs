//! PID file management for process lifecycle tracking.
//!
//! Handles writing/reading PID files and cleaning up orphan processes
//! that may remain after an unclean app shutdown (e.g., Cmd+Q on macOS).

use crate::domain::services::ServiceId;
use crate::error::Result;
use crate::infrastructure::paths;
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
    fs::read_to_string(&pid_path)
        .ok()?
        .trim()
        .parse()
        .ok()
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

    // Datastore services and PHP (which have version suffixes like "mariadb-10")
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

/// Checks if a process with the given PID is running AND matches our expected process.
fn is_our_process(pid: u32, expected_exe: &str) -> bool {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);

    sys.process(Pid::from_u32(pid))
        .map(|p| p.name().to_string_lossy().to_lowercase().contains(expected_exe))
        .unwrap_or(false)
}

/// Kills a process by PID.
///
/// On Unix: sends SIGTERM, waits briefly, then SIGKILL.
/// On Windows: uses `taskkill /T /F` to kill the entire process tree.
pub fn kill_process(pid: u32) {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
        std::thread::sleep(std::time::Duration::from_millis(100));
        libc::kill(pid as i32, libc::SIGKILL);
    }

    #[cfg(windows)]
    kill_process_tree_windows(pid);
}

/// Windows-specific: kills a process and all its children using taskkill.
#[cfg(windows)]
pub fn kill_process_tree_windows(pid: u32) {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

/// Cleans up all orphan processes from previous app sessions.
/// Returns a list of process descriptions that were cleaned up.
///
/// PID files are only removed if the process is confirmed dead.
/// This allows `start_service()` to detect orphan processes via PID files
/// if the kill didn't complete before the app restarted.
pub fn cleanup_orphan_processes() -> Result<Vec<String>> {
    let mut cleaned = vec![];

    for name in list_pid_files() {
        if let Some(pid) = read_pid_file(&name) {
            let expected_exe = expected_exe_pattern(&name);
            if is_our_process(pid, expected_exe) {
                info!(
                    "[PID] Found orphan process: {} (PID {}), killing...",
                    name, pid
                );
                kill_process(pid);
                cleaned.push(format!("{} (PID {})", name, pid));

                // Only remove PID file if process is actually dead
                if !is_our_process(pid, expected_exe) {
                    let _ = remove_pid_file(&name);
                } else {
                    debug!("[PID] Process {} still alive, keeping PID file", name);
                }
            } else {
                // Process not running, remove stale PID file
                debug!(
                    "[PID] Stale PID file: {} (PID {} not running)",
                    name, pid
                );
                let _ = remove_pid_file(&name);
            }
        } else {
            // Invalid PID file, remove it
            let _ = remove_pid_file(&name);
        }
    }

    Ok(cleaned)
}
