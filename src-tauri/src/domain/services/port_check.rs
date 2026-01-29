//! Port availability checking for services.
//!
//! Uses netstat2 for cross-platform port detection (macOS, Linux, Windows).

use crate::error::{AppError, Result};
use log::debug;
use netstat2::{
    get_sockets_info, AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, TcpState,
};
use std::path::PathBuf;
use sysinfo::{Pid, ProcessesToUpdate, System};

/// Information about a process using a port.
#[derive(Debug)]
pub struct PortUser {
    pub port: u16,
    pub pid: u32,
    pub process_name: String,
    pub exe_path: Option<PathBuf>,
}

/// Checks if a port is in use and returns info about the process using it.
pub fn check_port(port: u16) -> Result<Option<PortUser>> {
    debug!("[PortCheck] Checking if port {} is available...", port);

    let sockets = get_sockets_info(
        AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6,
        ProtocolFlags::TCP,
    )
    .map_err(|e| AppError::ConfigGeneration(format!("Failed to get socket info: {}", e)))?;

    for socket in sockets {
        if let ProtocolSocketInfo::Tcp(tcp_info) = socket.protocol_socket_info {
            if tcp_info.local_port == port && tcp_info.state == TcpState::Listen {
                if let Some(&pid) = socket.associated_pids.first() {
                    let (process_name, exe_path) = get_process_info(pid);
                    return Ok(Some(PortUser {
                        port,
                        pid,
                        process_name,
                        exe_path,
                    }));
                }
                // Port in use but couldn't get PID
                return Ok(Some(PortUser {
                    port,
                    pid: 0,
                    process_name: "unknown".to_string(),
                    exe_path: None,
                }));
            }
        }
    }

    debug!("[PortCheck] Port {} is available", port);
    Ok(None)
}

/// Gets the process name and executable path from a PID using sysinfo.
fn get_process_info(pid: u32) -> (String, Option<PathBuf>) {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);

    sys.process(Pid::from_u32(pid))
        .map(|p| {
            let name = p.name().to_string_lossy().to_string();
            let exe_path = p.exe().map(|e| e.to_path_buf());
            (name, exe_path)
        })
        .unwrap_or_else(|| (format!("PID {}", pid), None))
}
