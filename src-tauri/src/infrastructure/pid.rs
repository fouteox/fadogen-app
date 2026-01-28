//! PID file management for process lifecycle tracking.
//!
//! Handles writing/reading PID files and cleaning up orphan processes
//! that may remain after an unclean app shutdown (e.g., Cmd+Q on macOS).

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
fn read_pid_file(name: &str) -> Option<u32> {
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
    if pid_name == "caddy" {
        "caddy"
    } else if pid_name.starts_with("php-") {
        "php"
    } else if pid_name.starts_with("mariadb-") {
        "mariadbd"
    } else if pid_name.starts_with("mysql-") {
        "mysqld"
    } else if pid_name.starts_with("postgresql-") {
        "postgres"
    } else if pid_name.starts_with("redis-") {
        "redis-server"
    } else if pid_name.starts_with("valkey-") {
        "valkey-server"
    } else {
        pid_name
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
fn kill_process(pid: u32) {
    #[cfg(unix)]
    unsafe {
        // SIGTERM for graceful shutdown
        libc::kill(pid as i32, libc::SIGTERM);
        std::thread::sleep(std::time::Duration::from_millis(100));
        // SIGKILL to ensure termination
        libc::kill(pid as i32, libc::SIGKILL);
    }

    #[cfg(windows)]
    {
        use std::process::Command;
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/F"])
            .output();
    }
}

/// Cleans up all orphan processes from previous app sessions.
/// Returns a list of process descriptions that were cleaned up.
pub fn cleanup_orphan_processes() -> Result<Vec<String>> {
    let mut cleaned = vec![];

    for name in list_pid_files() {
        if let Some(pid) = read_pid_file(&name) {
            if is_our_process(pid, expected_exe_pattern(&name)) {
                info!("[PID] Found orphan process: {} (PID {}), killing...", name, pid);
                kill_process(pid);
                cleaned.push(format!("{} (PID {})", name, pid));
            } else {
                debug!("[PID] Stale PID file: {} (PID {} not running)", name, pid);
            }
        }
        // Always remove the PID file
        let _ = remove_pid_file(&name);
    }

    Ok(cleaned)
}
