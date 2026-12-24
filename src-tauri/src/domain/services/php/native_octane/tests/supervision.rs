use super::*;
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

/// A launch whose `php` is a shell script, in a tree of its own, on two
/// ports free when the test starts.
fn fake_launch(root: &Path, script: &str, from: u16) -> OctaneLaunch {
    let mut launch = launch(root);
    std::fs::create_dir_all(root.join("shop")).unwrap();
    std::fs::create_dir_all(root.join("bin/php85")).unwrap();
    write_script(&launch, script);
    std::fs::set_permissions(&launch.php_binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    let port = (from..u16::MAX)
        .step_by(2)
        .find(|&port| available(port) && available(port + 1))
        .expect("an unused pair of ports");
    launch.port = port;
    launch.admin_port = port + 1;
    launch
}

/// Replaces the script of a launch's `php`, once its ports are known.
fn write_script(launch: &OctaneLaunch, script: &str) {
    std::fs::write(&launch.php_binary, format!("#!/bin/sh\n{script}\n")).unwrap();
}

/// A shell line that starts a listener on `ports` as a child of the
/// script, in the server's process group as the FrankenPHP of Octane
/// is, and writes its PID to `pid_file`.
fn listen_line(root: &Path, ports: &[u16], pid_file: &Path) -> String {
    let listener = root.join("listen.py");
    std::fs::write(
            &listener,
            format!(
                "import socket, time\nheld = []\nfor port in {ports:?}:\n    s = socket.socket()\n    s.bind(('127.0.0.1', port))\n    s.listen()\n    held.append(s)\ntime.sleep(600)\n"
            ),
        )
        .unwrap();
    format!(
        "python3 '{}' & echo $! > '{}'",
        listener.display(),
        pid_file.display()
    )
}

async fn wait_for(servers: &NativeOctaneServers, id: &str, wanted: fn(&NativeOctaneState) -> bool) {
    for _ in 0..100 {
        if wanted(&servers.state(id)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!(
        "the server never reached the state: {:?}",
        servers.state(id)
    );
}

#[tokio::test]
async fn a_port_another_program_shares_is_not_the_servers() {
    // The group listens on the IPv4 loopback of a port, this test on
    // another loopback address of it, the IPv6 one where the host has
    // one: the port is shared, and is the server's once the test lets
    // its address go (#515).
    let foreign = other_loopback();
    let port = foreign.local_addr().expect("its address").port();
    let root = tempfile::tempdir().unwrap();
    let listen = listen_line(root.path(), &[port], &root.path().join("pid"));
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", &format!("{listen}; wait")]);
    let (mut child, group) = super::super::group::Group::spawn(&mut command).expect("spawned");
    let mut holders = PortHolders::Free;
    for _ in 0..200 {
        let pids = crate::domain::services::core::port_check::listening_socket_pids(port)
            .ok()
            .flatten()
            .unwrap_or_default();
        if pids.iter().any(|&pid| group.contains(pid)) {
            holders = port_holders(&group, port);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(holders, PortHolders::Shared);
    drop(foreign);
    // A child that another test spawns holds a copy of the address until it
    // runs its own program.
    for _ in 0..200 {
        holders = port_holders(&group, port);
        if holders == PortHolders::Server {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(holders, PortHolders::Server);
    group.kill();
    child.wait().expect("killed");
}

#[tokio::test]
async fn a_server_that_exits_while_starting_is_shown_with_its_last_lines() {
    let root = tempfile::tempdir().unwrap();
    let launch = fake_launch(
        root.path(),
        "echo 'INFO Booting'; echo 'Unable to locate FrankenPHP binary.' >&2; exit 3",
        22100,
    );
    let servers = NativeOctaneServers::default();
    let error = servers
        .start(launch.clone())
        .await
        .expect_err("the server exits before it listens");
    match error {
        ServiceError::NativeOctaneFailed { name, detail } => {
            assert_eq!(name, "shop");
            assert!(detail.contains("exited"), "{detail}");
            assert!(
                detail.contains("Unable to locate FrankenPHP binary."),
                "{detail}"
            );
        }
        other => panic!("{other:?}"),
    }
    match servers.state("project-1") {
        NativeOctaneState::Exited { status, output } => {
            assert!(status.contains('3'), "{status}");
            assert!(output.contains(&"INFO Booting".to_string()), "{output:?}");
        }
        other => panic!("{other:?}"),
    }
    // A stop forgets it: nothing is shown any more.
    servers.stop("project-1").await;
    assert_eq!(servers.state("project-1"), NativeOctaneState::Stopped);
}

#[tokio::test]
async fn a_server_runs_once_both_ports_listen_and_stops_with_its_group() {
    let root = tempfile::tempdir().unwrap();
    // The `php` starts a child of its own, as Octane starts FrankenPHP,
    // which listens on both ports once its workers boot, and both wait:
    // the stop must reach the child too.
    let marker = root.path().join("child.pid");
    let launch = fake_launch(root.path(), "", 22200);
    let listen = listen_line(root.path(), &[launch.port, launch.admin_port], &marker);
    write_script(&launch, &format!("{listen}; wait"));
    let servers = NativeOctaneServers::default();
    servers
        .start(launch.clone())
        .await
        .expect("the server starts");
    assert_eq!(
        servers.state("project-1"),
        NativeOctaneState::Running { port: launch.port }
    );
    // A second start of a running server changes nothing.
    servers.start(launch.clone()).await.expect("idempotent");

    let child: u32 = std::fs::read_to_string(&marker)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    servers.stop("project-1").await;
    assert_eq!(servers.state("project-1"), NativeOctaneState::Stopped);
    let alive = crate::infra::pid::process_exists;
    for _ in 0..50 {
        if !alive(child) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!alive(child), "the server's child outlived its stop");
}

#[tokio::test]
async fn a_running_server_that_exits_is_shown_exited_and_never_restarted() {
    let root = tempfile::tempdir().unwrap();
    let release = root.path().join("release");
    let marker = root.path().join("child.pid");
    let launch = fake_launch(root.path(), "", 22300);
    let listen = listen_line(root.path(), &[launch.port, launch.admin_port], &marker);
    write_script(
        &launch,
        &format!(
            "{listen}; while [ ! -e '{}' ]; do sleep 0.05; done; kill \"$(cat '{}')\"; echo 'Worker crashed' >&2; exit 9",
            release.display(),
            marker.display()
        ),
    );
    let servers = NativeOctaneServers::default();
    servers
        .start(launch.clone())
        .await
        .expect("the server starts");

    std::fs::write(&release, "").unwrap();
    wait_for(&servers, "project-1", |state| {
        matches!(state, NativeOctaneState::Exited { .. })
    })
    .await;
    wait_for(&servers, "project-1", |state| {
        matches!(state, NativeOctaneState::Exited { output, .. }
            if output.iter().any(|line| line == "Worker crashed"))
    })
    .await;
    match servers.state("project-1") {
        NativeOctaneState::Exited { status, .. } => assert!(status.contains('9'), "{status}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_listener_outside_the_server_group_is_not_its_readiness() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    // Hold both sockets throughout the probe. The child's announcement
    // synchronizes the test with listen(), independent of startup time.
    let foreign = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut command = Command::new("python3");
    command
        .args([
            "-c",
            r#"
import socket, sys
with socket.socket() as admin:
    admin.bind(("127.0.0.1", 0))
    admin.listen()
    print(admin.getsockname()[1], flush=True)
    sys.stdin.read()
"#,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let (mut child, group) = group::Group::spawn(&mut command).expect("spawn listener");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let admin = line.trim().parse().expect("admin port");
    let port = foreign.local_addr().unwrap().port();
    let admin_holders = port_holders(&group, admin);
    let foreign_holders = port_holders(&group, port);
    let ready = ports_ready(port, admin, |port| port_holders(&group, port));
    assert!(child.wait().unwrap().success());
    assert_eq!(admin_holders, PortHolders::Server);
    assert_eq!(foreign_holders, PortHolders::Shared);
    assert!(!ready, "a foreign listener made the server ready");
}

#[tokio::test]
async fn a_stop_waits_for_the_child_that_drains_after_its_php_exited() {
    let root = tempfile::tempdir().unwrap();
    // The `php` exits at once on SIGTERM, while its child, as a
    // FrankenPHP draining its requests, finishes a moment later: the
    // stop waits for it rather than killing it.
    let drained = root.path().join("drained");
    let launch = fake_launch(root.path(), "", 22700);
    let child = root.path().join("drain.py");
    std::fs::write(
            &child,
            format!(
                "import signal, socket, sys, time\n\
                 def drain(*_):\n    time.sleep(1)\n    open('{}', 'w').close()\n    sys.exit(0)\n\
                 signal.signal(signal.SIGTERM, drain)\n\
                 held = []\n\
                 for port in {:?}:\n    s = socket.socket()\n    s.bind(('127.0.0.1', port))\n    s.listen()\n    held.append(s)\n\
                 while True:\n    time.sleep(1)\n",
                drained.display(),
                [launch.port, launch.admin_port]
            ),
        )
        .unwrap();
    write_script(
        &launch,
        &format!("python3 '{}' & trap 'exit 0' TERM; wait", child.display()),
    );
    let servers = NativeOctaneServers::default();
    servers
        .start(launch.clone())
        .await
        .expect("the server starts");
    servers.stop("project-1").await;
    assert!(
        drained.exists(),
        "the stop killed the child before it drained"
    );
}

#[tokio::test]
async fn a_line_read_after_the_exit_was_seen_still_shows() {
    let root = tempfile::tempdir().unwrap();
    let release = root.path().join("release");
    let detached = root.path().join("detached");
    let marker = root.path().join("child.pid");
    let launch = fake_launch(root.path(), "", 22800);
    let listen = listen_line(root.path(), &[launch.port, launch.admin_port], &marker);
    // A process that left the server's group keeps its stderr and prints
    // the last line a moment after the `php` exited: its reader gets it
    // once the exit was already seen.
    let late = root.path().join("late.py");
    let print = root.path().join("print");
    std::fs::write(
        &late,
        r#"
import os, sys, time
os.setsid()
open(sys.argv[1], "w").close()
deadline = time.monotonic() + 15
while not os.path.exists(sys.argv[2]):
    if time.monotonic() >= deadline:
        sys.exit(1)
    time.sleep(0.01)
print("Fatal error: late", file=sys.stderr, flush=True)
"#,
    )
    .unwrap();
    write_script(
        &launch,
        &format!(
            "{listen}; while [ ! -e '{}' ]; do sleep 0.05; done; python3 '{}' '{}' '{}' & while [ ! -e '{}' ]; do sleep 0.05; done; exit 9",
            release.display(),
            late.display(),
            detached.display(),
            print.display(),
            detached.display()
        ),
    );
    let servers = NativeOctaneServers::default();
    servers
        .start(launch.clone())
        .await
        .expect("the server starts");
    std::fs::write(&release, "").unwrap();
    wait_for(&servers, "project-1", |state| {
        matches!(state, NativeOctaneState::Exited { .. })
    })
    .await;
    std::fs::write(print, "").unwrap();
    wait_for(&servers, "project-1", |state| {
        matches!(state, NativeOctaneState::Exited { output, .. }
                if output.iter().any(|line| line == "Fatal error: late"))
    })
    .await;
    servers.stop("project-1").await;
}

#[tokio::test]
async fn a_port_held_by_another_program_refuses_the_start() {
    let root = tempfile::tempdir().unwrap();
    // This test process holds the server port: not a PHP, never killed.
    // Another test can take the port fake_launch found free before the
    // bind, so the search goes on past it.
    let mut from = 22400;
    let (launch, _held) = loop {
        let launch = fake_launch(root.path(), "sleep 600", from);
        match TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, launch.port)) {
            Ok(held) => break (launch, held),
            Err(_) => from = launch.port.checked_add(2).expect("another candidate port"),
        }
    };
    let servers = NativeOctaneServers::default();
    let held_port = launch.port;
    let error = servers.start(launch).await.expect_err("the port is taken");
    assert!(
        matches!(error, ServiceError::PortInUse {port,..} if port==held_port),
        "refused before anything ran: {error:?}"
    );
    assert_eq!(servers.state("project-1"), NativeOctaneState::Stopped);
}

#[tokio::test]
async fn freeing_the_ports_of_a_project_leaves_another_program_alone() {
    let root = tempfile::tempdir().unwrap();
    let launch = fake_launch(root.path(), "sleep 600", 22500);
    // This test process holds the admin port: not a PHP, never killed.
    let held =
        TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, launch.admin_port)).unwrap();
    let servers = NativeOctaneServers::default();

    servers
        .stop_and_free(
            "project-1",
            &[launch.port, launch.admin_port],
            &launch.bin_dir,
            &launch.caddyfile,
        )
        .await;

    assert_eq!(servers.state("project-1"), NativeOctaneState::Stopped);
    assert_eq!(held.local_addr().unwrap().port(), launch.admin_port);
    assert!(
        TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, launch.admin_port)).is_err(),
        "the port is still held by its program"
    );
}

fn available(port: u16) -> bool {
    use crate::domain::services::core::port_check;
    port_check::is_loopback_port_bindable(port)
        && match port_check::listening_socket_pids(port) {
            Ok(pids) => pids.is_none(),
            Err(_) => panic!("cannot inspect the listeners on {port}"),
        }
}

#[test]
fn the_fixture_skips_a_port_listening_on_another_address() {
    let foreign = other_loopback();
    let port = foreign.local_addr().unwrap().port();
    assert!(!available(port), "another listener already owns {port}");
}

fn other_loopback() -> TcpListener {
    if crate::domain::services::core::port_check::is_ipv6_loopback_bindable() {
        TcpListener::bind("[::1]:0")
    } else {
        TcpListener::bind("127.0.0.2:0")
    }
    .expect("another loopback address")
}
