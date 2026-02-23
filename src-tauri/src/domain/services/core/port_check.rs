//! Port availability checking for services.
//!
//! Uses netstat2 for cross-platform port detection (macOS, Linux, Windows).

use crate::domain::services::error::{Result, ServiceError};
use log::{debug, warn};
use netstat2::{AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, TcpState, get_sockets_info};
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
    .map_err(|e| ServiceError::ConfigGeneration(format!("Failed to get socket info: {}", e)))?;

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

/// Checks if a port is available, returning an error if occupied.
pub fn require_available(port: u16, service_name: &str) -> Result<()> {
    if let Some(user) = check_port(port)? {
        let process_info = format!("{} (PID {})", user.process_name, user.pid);
        warn!(
            "[{}] Port {} in use by {}",
            service_name, port, process_info
        );
        return Err(ServiceError::PortInUse {
            port: user.port,
            process_info,
        });
    }
    Ok(())
}

/// Checks if a port is available by attempting to bind to it.
pub fn is_port_bindable(port: u16) -> bool {
    use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};

    let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    TcpListener::bind(addr).is_ok()
}

/// Waits for a port to be released by attempting to bind to it.
pub async fn wait_for_port_release(port: u16, timeout: std::time::Duration) {
    use tokio::time::{Instant, sleep};

    let start = Instant::now();
    let poll_interval = std::time::Duration::from_millis(200);

    while start.elapsed() < timeout {
        if is_port_bindable(port) {
            debug!(
                "[PortCheck] Port {} released after {:?}",
                port,
                start.elapsed()
            );
            return;
        }
        sleep(poll_interval).await;
    }

    debug!(
        "[PortCheck] Port {} still in use after {:?}, continuing",
        port, timeout
    );
}
