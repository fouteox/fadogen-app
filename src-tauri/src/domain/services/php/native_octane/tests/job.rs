use std::process::{Command, Stdio};
use std::time::Duration;

use super::super::group::Group;

const PING: &str = r"C:\Windows\System32\PING.EXE";

/// The PIDs of all live `PING.EXE` processes.
fn ping_pids() -> Vec<u32> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let mut sys = System::new().expect("process table");
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    sys.processes()
        .iter()
        .filter(|(_, process)| process.name().eq_ignore_ascii_case("PING.EXE"))
        .map(|(pid, _)| pid.as_u32())
        .collect()
}

#[test]
fn the_job_holds_what_its_process_started_after_it_exited_and_kills_it() {
    let mut command = Command::new(r"C:\Windows\System32\cmd.exe");
    command
        .args([
            "/d",
            "/c",
            "start",
            "",
            "/b",
            PING,
            "-n",
            "120",
            "127.0.0.1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let (mut child, group) = Group::spawn(&mut command).expect("spawned in its job");
    // The process was resumed once in the job: it ran and exited.
    assert!(child.wait().expect("cmd exits").success());
    assert!(group.runs(), "the job lost what cmd started");
    let pings: Vec<_> = ping_pids()
        .into_iter()
        .filter(|&pid| group.contains(pid))
        .collect();
    assert_eq!(pings.len(), 1, "{pings:?}");

    group.kill();
    // Check the OS independently because the job handle is now closed.
    for _ in 0..50 {
        if !ping_pids().contains(&pings[0]) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the child of the job is still running");
}

#[test]
fn closing_the_job_kills_what_it_holds() {
    // The app killed without its shutdown closes the job, and no server
    // outlives it.
    let mut command = Command::new(PING);
    command
        .args(["-n", "120", "127.0.0.1"])
        .stdout(Stdio::null());
    let (mut child, group) = Group::spawn(&mut command).expect("spawned in its job");
    drop(group);
    let mut exited = None;
    for _ in 0..50 {
        exited = child.try_wait().expect("watched");
        if exited.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(exited.is_some(), "the program outlived its job");
}

#[tokio::test]
async fn a_server_that_never_listened_does_not_take_the_stop() {
    let free = std::net::TcpListener::bind("127.0.0.1:0")
        .expect("a port")
        .local_addr()
        .expect("its address")
        .port();
    let mut command = Command::new(PING);
    command
        .args(["-n", "120", "127.0.0.1"])
        .stdout(Stdio::null());
    let (mut child, group) = Group::spawn(&mut command).expect("spawned in its job");
    assert!(!group.ask_to_stop(free).await);
    group.kill();
    child.wait().expect("killed");
}

#[tokio::test]
async fn a_listener_outside_the_job_never_gets_the_stop() {
    // A server that exited left its admin port to another program,
    // here the test itself: the stop must not reach it.
    let foreign = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    foreign.set_nonblocking(true).expect("nonblocking");
    let port = foreign.local_addr().expect("its address").port();
    let mut command = Command::new(PING);
    command
        .args(["-n", "120", "127.0.0.1"])
        .stdout(Stdio::null());
    let (mut child, group) = Group::spawn(&mut command).expect("spawned in its job");
    assert!(!group.ask_to_stop(port).await);
    assert_eq!(
        foreign.accept().map(|_| ()).map_err(|e| e.kind()),
        Err(std::io::ErrorKind::WouldBlock),
        "the stop reached a listener of another program"
    );
    group.kill();
    child.wait().expect("killed");
}

#[tokio::test]
async fn a_port_shared_with_another_program_never_gets_the_stop() {
    // The job listens on the IPv4 loopback of the admin port, another
    // program on its IPv6 loopback: a request to `localhost` could
    // reach either, so the stop goes to neither.
    use std::io::{BufRead, BufReader, Write};

    // Keep IPv4 bound while the parent claims the same port on IPv6.
    // If another test already holds IPv6, ask for a new pair.
    let mut command = Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            r#"
                $ErrorActionPreference = 'Stop'
                do {
                    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
                    $listener.Start()
                    [Console]::WriteLine($listener.LocalEndpoint.Port)
                    $reply = [Console]::ReadLine()
                    $pending = $listener.Pending()
                    $listener.Stop()
                } while ($reply -eq 'retry')
                if ($pending) { exit 1 }
            "#,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let (mut child, group) = Group::spawn(&mut command).expect("spawned in its job");
    let mut input = child.stdin.take().expect("piped input");
    let output = child.stdout.take().expect("piped output");
    let bind = tokio::task::spawn_blocking(move || {
        for line in BufReader::new(output).lines() {
            let port: u16 = line.expect("listener output").parse().expect("IPv4 port");
            match std::net::TcpListener::bind(("::1", port)) {
                Ok(listener) => return (listener, port, input),
                Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                    writeln!(input, "retry").expect("request another IPv4 port");
                }
                Err(error) => panic!("cannot bind IPv6 port {port}: {error}"),
            }
        }
        panic!("the job exited before announcing a shared port");
    });
    // PowerShell takes seconds to start on a loaded Arm64 runner, and has
    // taken more than 20 there. This only bounds a listener that never comes.
    let (foreign, port, input) = tokio::time::timeout(Duration::from_secs(90), bind)
        .await
        .expect("listener startup timed out")
        .expect("listener setup");
    foreign.set_nonblocking(true).expect("nonblocking");
    let owners = crate::domain::services::core::port_check::listening_socket_pids(port)
        .expect("list socket owners")
        .expect("both sockets are listening");
    assert!(
        owners.contains(&child.id()),
        "missing job listener: {owners:?}"
    );
    assert!(
        owners.contains(&std::process::id()),
        "missing foreign listener: {owners:?}"
    );
    assert!(group.contains(child.id()));
    assert!(!group.ask_to_stop(port).await);
    assert_eq!(
        foreign.accept().map(|_| ()).map_err(|e| e.kind()),
        Err(std::io::ErrorKind::WouldBlock),
        "the stop reached a listener of another program"
    );
    drop(input);
    let wait = tokio::task::spawn_blocking(move || child.wait());
    let status = tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("listener shutdown timed out")
        .expect("wait for the listener")
        .expect("listener exit status");
    assert!(
        status.success(),
        "the job listener received a connection or failed: {status}"
    );
}
