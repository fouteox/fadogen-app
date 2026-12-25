//! Port availability checking for services.
//!
//! Uses netstat2 for cross-platform port detection (macOS, Linux, Windows).

mod owner;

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
        if let ProtocolSocketInfo::Tcp(tcp_info) = socket.protocol_socket_info
            && tcp_info.local_port == port
            && tcp_info.state == TcpState::Listen
        {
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

    debug!("[PortCheck] Port {} is available", port);
    Ok(None)
}

/// Async wrapper over [`check_port`]; runs the socket-table scan off the async
/// runtime's worker threads.
pub async fn check_port_async(port: u16) -> Result<Option<PortUser>> {
    tokio::task::spawn_blocking(move || check_port(port))
        .await
        .map_err(|e| ServiceError::ConfigGeneration(format!("Port-check task panicked: {e}")))?
}

/// Every TCP port a process of this machine listens on, over either address
/// family.
pub fn listening_ports() -> Result<std::collections::BTreeSet<u16>> {
    let sockets = get_sockets_info(
        AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6,
        ProtocolFlags::TCP,
    )
    .map_err(|e| ServiceError::ConfigGeneration(format!("Failed to get socket info: {}", e)))?;
    Ok(sockets
        .into_iter()
        .filter_map(|socket| match socket.protocol_socket_info {
            ProtocolSocketInfo::Tcp(tcp_info) if tcp_info.state == TcpState::Listen => {
                Some(tcp_info.local_port)
            }
            _ => None,
        })
        .collect())
}

/// Returns the PIDs holding a LISTEN socket on `port`, or `None` if nothing is
/// listening there yet.
///
/// Used as a startup-readiness probe: a freshly-spawned service is up once *our*
/// process appears among the holders. The full `associated_pids` set is returned
/// (not just the first) because a forking server shares its listening socket with
/// children, php-fpm's master keeps the socket it created while pre-forking
/// workers, and PostgreSQL's postmaster shares it with backends, so checking the
/// whole set, which always includes the master/postmaster we spawned, avoids
/// mistaking a worker's PID for "not ours".
///
/// A `Some` with an empty set means the socket is in LISTEN state but the OS would
/// not name its owner (a transient resolution miss). Callers that already know
/// their own child is alive may treat that as a soft positive.
pub fn listening_socket_pids(port: u16) -> Result<Option<Vec<u32>>> {
    Ok(listening_socket_holders(port)?.map(|sockets| sockets.into_iter().flatten().collect()))
}

/// Returns the holders of each LISTEN socket on `port`, one set per socket, its
/// IPv4 and IPv6 addresses apart, or `None` if nothing is listening there. A
/// socket whose owner the OS would not name has an empty set, as in
/// [`listening_socket_pids`], which merges them.
pub fn listening_socket_holders(port: u16) -> Result<Option<Vec<Vec<u32>>>> {
    let sockets = get_sockets_info(
        AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6,
        ProtocolFlags::TCP,
    )
    .map_err(|e| ServiceError::ConfigGeneration(format!("Failed to get socket info: {}", e)))?;

    let holders: Vec<Vec<u32>> = sockets
        .into_iter()
        .filter_map(|socket| match socket.protocol_socket_info {
            ProtocolSocketInfo::Tcp(tcp_info)
                if tcp_info.local_port == port && tcp_info.state == TcpState::Listen =>
            {
                Some(socket.associated_pids)
            }
            _ => None,
        })
        .collect();

    Ok((!holders.is_empty()).then_some(holders))
}

/// Whether `port` is listening and held by the process `pid`, the readiness of
/// a freshly-spawned service whose port was free before the spawn. An empty
/// holder set is the soft positive [`listening_socket_pids`] describes.
pub fn is_listening_as(port: u16, pid: u32) -> Result<bool> {
    Ok(listening_socket_pids(port)?.is_some_and(|pids| pids.is_empty() || pids.contains(&pid)))
}

/// Gets the process name and executable path from a PID using sysinfo.
fn get_process_info(pid: u32) -> (String, Option<PathBuf>) {
    System::new()
        .ok()
        .and_then(|mut sys| {
            sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
            sys.process(Pid::from_u32(pid)).map(|p| {
                let name = p.name().to_string_lossy().to_string();
                let exe_path = p.exe().map(|e| e.to_path_buf());
                (name, exe_path)
            })
        })
        .unwrap_or_else(|| (format!("PID {}", pid), None))
}

/// Checks if a port is available, returning an error if occupied.
pub fn require_available(port: u16, service_name: &str) -> Result<()> {
    if let Some(user) = check_port(port)? {
        warn!(
            "[{}] Port {} in use by {} (PID {})",
            service_name, port, user.process_name, user.pid
        );
        return Err(port_in_use(&user));
    }
    Ok(())
}

/// The error for a port another program holds. Under Windows, System, PID 4,
/// owns the sockets of the servers of the kernel: most often HTTP.sys, the
/// HTTP server that listens for every program that registered an address
/// with it, but also SMB on 445. Windows documents no way to tell which of
/// them holds a port, nor which program registered it with HTTP.sys, and the
/// user can neither stop nor identify System. So the error says what is
/// known: System holds the port, the programs known to serve through HTTP.sys
/// that run, and the command that lists each registration, issue #491.
pub fn port_in_use(user: &PortUser) -> ServiceError {
    if cfg!(windows) && user.pid == SYSTEM_PID {
        let names: Vec<_> = running_services()
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        return held_by_system(user.port, &names);
    }
    let port = user.port;
    let process_info = format!("{} (PID {})", user.process_name, user.pid);
    match owner::identify(user) {
        Some(owner::Owner::Engine(service)) => ServiceError::PortPublished {
            port,
            process_info,
            service,
            command: published_port_command(port),
        },
        Some(owner::Owner::Service(service, command)) => ServiceError::PortManaged {
            port,
            process_info,
            service,
            command,
        },
        None => ServiceError::PortInUse { port, process_info },
    }
}

// Docker's publish filter matches the container port. Each line of docker
// port ends with the actual host binding, including for IPv6 and port ranges.
fn published_port_command(port: u16) -> String {
    if cfg!(windows) {
        format!("docker ps -q | Where-Object {{ (docker port $_) -match '/tcp -> .*:{port}$' }}")
    } else {
        format!(
            "docker ps -q | while read -r id; do if docker port \"$id\" | grep -Eq '/tcp -> .*:{port}$'; then echo \"$id\"; fi; done"
        )
    }
}

/// The process Windows names for a socket of a server of the kernel.
const SYSTEM_PID: u32 = 4;

/// The names of the Windows services running now, none when they cannot be
/// listed: the error then gives the command that lists the programs.
#[cfg(windows)]
fn running_services() -> Vec<(u32, String)> {
    crate::infra::windows_services::running_services().unwrap_or_else(|e| {
        warn!("[PortCheck] The running services of Windows could not be listed: {e}");
        Vec::new()
    })
}

#[cfg(not(windows))]
fn running_services() -> Vec<(u32, String)> {
    Vec::new()
}

/// The programs known to register their addresses with HTTP.sys, by the name
/// the Service Control Manager keys their service with, which no locale
/// translates, and the name the user knows them by. The services of SQL
/// Server Reporting Services before 2017 carry their instance after
/// `ReportServer$`.
const HTTP_SYS_PROGRAMS: &[(&str, &str)] = &[
    ("W3SVC", "IIS"),
    ("WAS", "IIS"),
    ("MsDepSvc", "Web Deploy"),
    (
        "SQLServerReportingServices",
        "SQL Server Reporting Services",
    ),
    ("ReportServer", "SQL Server Reporting Services"),
    ("PowerBIReportServer", "Power BI Report Server"),
];

/// The error for `port`, held by System while the services `running` run.
fn held_by_system(port: u16, running: &[String]) -> ServiceError {
    let mut programs: Vec<&str> = Vec::new();
    for (service, program) in HTTP_SYS_PROGRAMS {
        let runs = running.iter().any(|name| {
            name.eq_ignore_ascii_case(service)
                || (*service == "ReportServer"
                    && name
                        .get(..service.len() + 1)
                        .is_some_and(|head| head.eq_ignore_ascii_case("ReportServer$")))
        });
        if runs && !programs.contains(program) {
            programs.push(program);
        }
    }
    if programs.is_empty() {
        ServiceError::PortHeldBySystem { port }
    } else {
        ServiceError::PortHeldBySystemWithHttpSysClients {
            port,
            programs: programs.join(", "),
        }
    }
}

/// Checks if a port is available by attempting to bind to it.
pub fn is_port_bindable(port: u16) -> bool {
    use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};

    let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    TcpListener::bind(addr).is_ok()
}

/// Whether `port` binds on both loopback addresses: `127.0.0.1`, and `[::1]`
/// unless a program holds it there. A server bound with `default_bind
/// 127.0.0.1 [::1]` needs it free on both, and a listener on `[::1]` alone
/// does not stop the IPv4 bind. A host without IPv6, or without its
/// loopback address, refuses the `[::1]` bind for another reason, and has
/// nothing there to hold the port.
pub fn is_loopback_port_bindable(port: u16) -> bool {
    use std::net::{Ipv6Addr, SocketAddrV6, TcpListener};

    is_port_bindable(port)
        && match TcpListener::bind(SocketAddrV6::new(Ipv6Addr::LOCALHOST, port, 0, 0)) {
            Ok(_) => true,
            Err(e) => e.kind() != std::io::ErrorKind::AddrInUse,
        }
}

/// Whether the host has an IPv6 loopback to listen on: a kernel booted
/// with IPv6 disabled, or a container without it, refuses `[::1]`.
pub fn is_ipv6_loopback_bindable() -> bool {
    std::net::TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, 0)).is_ok()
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

/// Waits until nothing listens on `port` any more, read from the socket table,
/// and tells whether it got there before `timeout`. A bind probe cannot tell
/// for a port below 1024 under Linux, where an unprivileged process is refused
/// the bind whoever holds the port.
pub async fn wait_until_unheld(port: u16, timeout: std::time::Duration) -> Result<bool> {
    use tokio::time::{Instant, sleep};

    let deadline = Instant::now() + timeout;
    loop {
        let held = tokio::task::spawn_blocking(move || listening_socket_pids(port))
            .await
            .map_err(|e| ServiceError::ConfigGeneration(format!("Port-check task panicked: {e}")))??
            .is_some();
        if !held {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        sleep(std::time::Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};

    fn running(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn a_port_system_holds_names_the_http_sys_programs_that_run() {
        // What the windows-2025 runner reports while IIS serves port 80:
        // W3SVC and WAS both stand for IIS, named once, as what runs and
        // never as the holder, with the command that shows the holder.
        let error = held_by_system(80, &running(&["Dnscache", "w3svc", "WAS", "WinRM"]));
        assert!(
            matches!(&error, ServiceError::PortHeldBySystemWithHttpSysClients { port: 80, programs } if programs == "IIS"),
            "{error:?}"
        );
        let message = error.to_string();
        assert!(message.contains("the System process"), "{message}");
        assert!(message.contains("this computer runs IIS."), "{message}");
        assert!(
            message.contains("netsh http show servicestate view=requestq"),
            "{message}"
        );

        // A Reporting Services instance of before 2017 carries its name
        // after `ReportServer$`; the programs keep the order of the table.
        let error = held_by_system(80, &running(&["ReportServer$SQL2016", "MsDepSvc"]));
        assert!(
            matches!(&error, ServiceError::PortHeldBySystemWithHttpSysClients { programs, .. }
                if programs == "Web Deploy, SQL Server Reporting Services"),
            "{error:?}"
        );
    }

    #[test]
    fn a_port_system_holds_while_no_http_sys_program_runs_gives_the_command() {
        // WinRM registers its own addresses with HTTP.sys, never port 80, and
        // a service whose name only starts like one of the table is not it.
        let error = held_by_system(80, &running(&["WinRM", "ReportServerX", "W3SVCX"]));
        assert!(
            matches!(error, ServiceError::PortHeldBySystem { port: 80 }),
            "{error:?}"
        );
        assert!(
            error
                .to_string()
                .contains("netsh http show servicestate view=requestq"),
            "{error}"
        );
    }

    #[test]
    fn the_listening_ports_are_those_of_every_process_while_they_listen() {
        let listener =
            TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("bind ephemeral");
        let port = listener.local_addr().expect("addr").port();
        assert!(listening_ports().expect("query sockets").contains(&port));
        drop(listener);
        // Awaited for the same reason as in `is_listening_as_follows_our_own_listener`.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while listening_ports().expect("query sockets").contains(&port) {
            assert!(
                std::time::Instant::now() < deadline,
                "port {port} still listens"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[tokio::test]
    async fn wait_until_unheld_follows_the_listener() {
        let listener =
            TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("bind ephemeral");
        let port = listener.local_addr().expect("addr").port();

        let short = std::time::Duration::from_millis(200);
        assert!(!wait_until_unheld(port, short).await.expect("query sockets"));
        drop(listener);
        assert!(wait_until_unheld(port, short).await.expect("query sockets"));
    }

    /// The singletons' readiness: true while our process listens on the port,
    /// false once nothing does.
    #[test]
    fn is_listening_as_follows_our_own_listener() {
        let listener =
            TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("bind ephemeral");
        let port = listener.local_addr().expect("addr").port();

        assert!(is_listening_as(port, std::process::id()).expect("query sockets"));
        drop(listener);
        // A child that another test spawns at this moment holds a copy of the
        // socket until its exec closes it, so the release is awaited.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while is_listening_as(port, std::process::id()).expect("query sockets") {
            assert!(
                std::time::Instant::now() < deadline,
                "port {port} is still reported as ours after the listener was dropped"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// A port held by our own process is reported as listening, and our PID is
    /// among the holders (or the set is an unresolved-but-listening empty set).
    /// This is exactly the startup-readiness signal services rely on.
    #[test]
    fn listening_socket_pids_reports_our_own_listener() {
        let listener =
            TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("bind ephemeral");
        let port = listener.local_addr().expect("addr").port();

        let pids = listening_socket_pids(port)
            .expect("query sockets")
            .expect("port should be in LISTEN state");

        assert!(
            pids.is_empty() || pids.contains(&std::process::id()),
            "expected our own PID among holders (or an unresolved empty set), got {pids:?}"
        );
    }
}
