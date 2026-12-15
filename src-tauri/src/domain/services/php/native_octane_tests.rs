use super::*;
use crate::domain::services::core::port_check::PortUser;

/// The Caddyfile stub of laravel/octane 2.x,
/// `src/Commands/stubs/Caddyfile`, as a project installs it.
const OCTANE_2_STUB: &str = r#"{
	{$CADDY_GLOBAL_OPTIONS}

	admin {$CADDY_SERVER_ADMIN_HOST}:{$CADDY_SERVER_ADMIN_PORT}

	frankenphp {
		worker {
			file "{$APP_PUBLIC_PATH}/frankenphp-worker.php"
			{$CADDY_SERVER_WORKER_DIRECTIVE}
			{$CADDY_SERVER_WATCH_DIRECTIVES}
		}
	}
}

{$CADDY_EXTRA_CONFIG}

{$CADDY_SERVER_SERVER_NAME} {
	log {
		level {$CADDY_SERVER_LOG_LEVEL}
	}

	route {
		root * "{$APP_PUBLIC_PATH}"
		encode zstd br gzip

		{$CADDY_SERVER_EXTRA_DIRECTIVES}

		php_server {
			index frankenphp-worker.php
			try_files {path} frankenphp-worker.php
			resolve_root_symlink
		}
	}
}
"#;

fn stub_path() -> PathBuf {
    PathBuf::from("/projects/shop").join(OCTANE_STUB)
}

#[test]
fn the_caddyfile_binds_the_loopback_and_loads_frankenphp_extensions() {
    let rendered = render_caddyfile(
        OCTANE_2_STUB,
        &stub_path(),
        Path::new("/data/bin/php85/frankenphp/extensions"),
        true,
    )
    .expect("the stub of Octane 2 renders");
    let lines: Vec<&str> = rendered.lines().collect();
    let options = lines
        .iter()
        .position(|line| line.trim() == "{$CADDY_GLOBAL_OPTIONS}")
        .expect("the global options stay");
    assert_eq!(lines[options + 1], "\tdefault_bind 127.0.0.1 [::1]");
    // A host without an IPv6 loopback, where Caddy could not bind `[::1]`.
    let ipv4 = render_caddyfile(
        OCTANE_2_STUB,
        &stub_path(),
        Path::new("/data/bin/php85/frankenphp/extensions"),
        false,
    )
    .expect("the stub of Octane 2 renders");
    assert_eq!(
        ipv4.lines().nth(options + 1),
        Some("\tdefault_bind 127.0.0.1")
    );
    let block = lines
        .iter()
        .position(|line| *line == "\tfrankenphp {")
        .expect("the frankenphp block stays");
    assert_eq!(
        lines[block + 1],
        "\t\tphp_ini extension_dir `\"/data/bin/php85/frankenphp/extensions\"`"
    );
    // Nothing else changes: the two lines out, the stub is back.
    let restored: String = rendered
        .split_inclusive('\n')
        .filter(|line| !line.contains("default_bind") && !line.contains("php_ini extension_dir"))
        .collect();
    assert_eq!(restored, OCTANE_2_STUB);
}

#[test]
fn a_stub_without_either_line_is_refused_with_its_path() {
    let without_options = OCTANE_2_STUB.replace("\t{$CADDY_GLOBAL_OPTIONS}\n", "");
    let without_block = OCTANE_2_STUB.replace("\tfrankenphp {\n", "\tphp {\n");
    for stub in [without_options, without_block, String::new()] {
        let error = render_caddyfile(&stub, &stub_path(), Path::new("/ext"), true)
            .expect_err("a stub Fadogen cannot render around is refused");
        assert!(
            matches!(
                &error,
                ServiceError::OctaneCaddyfileUnusable { path } if path == &stub_path().display().to_string()
            ),
            "{error:?}"
        );
    }
}

#[test]
fn the_extension_directory_reaches_php_as_a_quoted_ini_string() {
    let rendered = render_caddyfile(
        OCTANE_2_STUB,
        &stub_path(),
        Path::new(r"C:\Users\Jean (Work) & Co!\o'brien\{$HOME}\ext"),
        true,
    )
    .expect("an odd directory renders");
    let line = rendered
        .lines()
        .find(|line| line.contains("php_ini extension_dir"))
        .expect("the directive is written");
    assert_eq!(
        line.trim(),
        r#"php_ini extension_dir `"C:\\Users\\Jean (Work) & Co!\\o'brien\\{\$HOME}\\ext"`"#
    );
    assert!(
        !rendered.contains("{$HOME}"),
        "Caddy would replace a {{$NAME}} with the environment"
    );
}

#[test]
fn an_extension_directory_caddy_cannot_read_literally_is_refused() {
    for directory in ["/data/odd`dir", "/data/odd\ndir"] {
        assert!(matches!(
            render_caddyfile(OCTANE_2_STUB, &stub_path(), Path::new(directory), true),
            Err(ServiceError::InvalidInput(_))
        ));
    }
}

#[test]
fn a_missing_stub_is_refused_with_its_path() {
    let project = tempfile::tempdir().expect("project tree");
    let target = project.path().join("rendered/Caddyfile");
    let error = write_caddyfile(project.path(), Path::new("/ext"), &target)
        .expect_err("a project without Octane installed has no stub");
    assert!(
        matches!(
            &error,
            ServiceError::OctaneCaddyfileUnusable { path }
                if path == &project.path().join(OCTANE_STUB).display().to_string()
        ),
        "{error:?}"
    );
    assert!(!target.exists());

    let stub = project.path().join(OCTANE_STUB);
    std::fs::create_dir_all(stub.parent().unwrap()).unwrap();
    std::fs::write(&stub, OCTANE_2_STUB).unwrap();
    write_caddyfile(project.path(), Path::new("/ext"), &target).expect("written");
    // The IPv6 loopback is bound where this host has one.
    let bind = if crate::domain::services::core::port_check::is_ipv6_loopback_bindable() {
        "\tdefault_bind 127.0.0.1 [::1]\n"
    } else {
        "\tdefault_bind 127.0.0.1\n"
    };
    assert!(std::fs::read_to_string(&target).unwrap().contains(bind));
}

fn launch(root: &Path) -> OctaneLaunch {
    OctaneLaunch {
        project_id: "project-1".into(),
        project_name: "shop".into(),
        project_path: root.join("shop"),
        php_binary: root.join("bin/php85/php-cli"),
        php_config_dir: root.join("bin/php85"),
        frankenphp_dir: root.join("bin/php85/frankenphp"),
        caddyfile: root.join("native-octane/project-1/Caddyfile"),
        state_dir: root.join("native-octane/project-1"),
        port: 20010,
        admin_port: 20011,
        bin_dir: root.join("bin"),
    }
}

fn holder(name: &str, exe: Option<&str>) -> PortUser {
    PortUser {
        port: 20010,
        pid: 4242,
        process_name: name.into(),
        exe_path: exe.map(PathBuf::from),
    }
}

fn arguments(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

#[test]
fn only_the_frankenphp_of_the_app_on_the_project_caddyfile_counts_as_a_server_left_behind() {
    let bin = Path::new("/data/bin");
    let caddyfile = Path::new("/data/native-octane/project-1/Caddyfile");
    let leftover = "/data/bin/php85/frankenphp/frankenphp";
    let octane = arguments(&[
        leftover,
        "run",
        "-c",
        "/data/native-octane/project-1/Caddyfile",
    ]);
    let left =
        |user: &PortUser, arguments: &[OsString]| left_by_the_app(user, arguments, bin, caddyfile);
    assert!(left(&holder("frankenphp", Some(leftover)), &octane));
    // A binary a refresh replaced still runs, under the name Linux gives it.
    let replaced = format!("{leftover} (deleted)");
    assert!(left(&holder("frankenphp", Some(&replaced)), &octane));
    // A PHP the user runs through the shim of the app runs from its
    // runtimes too, and keeps its port.
    let shim = "/data/bin/php85/php-cli";
    assert!(!left(
        &holder("php-cli", Some(shim)),
        &arguments(&[shim, "-S", "127.0.0.1:20010"])
    ));
    // So does a FrankenPHP of the app's runtimes on anything but this
    // project's Caddyfile, and one the user installed.
    for other in [
        arguments(&[leftover, "php-server", "--listen", "127.0.0.1:20010"]),
        arguments(&[
            leftover,
            "run",
            "-c",
            "/data/native-octane/project-2/Caddyfile",
        ]),
        arguments(&[leftover, "run", "/data/native-octane/project-1/Caddyfile"]),
    ] {
        assert!(
            !left(&holder("frankenphp", Some(leftover)), &other),
            "{other:?}"
        );
    }
    assert!(!left(
        &holder("frankenphp", Some("/usr/local/bin/frankenphp")),
        &octane
    ));
    // And a holder the OS does not name.
    assert!(!left(&holder("frankenphp", None), &octane));
    let unnamed = PortUser {
        pid: 0,
        ..holder("frankenphp", Some(leftover))
    };
    assert!(!left(&unnamed, &octane));
}

#[cfg(unix)]
#[test]
fn the_caddyfile_octane_resolved_is_the_project_one() {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::write(real.join("Caddyfile"), "").unwrap();
    let linked = root.path().join("linked");
    std::os::unix::fs::symlink(&real, &linked).unwrap();
    let resolved = std::fs::canonicalize(real.join("Caddyfile")).unwrap();
    let leftover = root.path().join("bin/php85/frankenphp/frankenphp");
    let octane = vec![
        leftover.clone().into_os_string(),
        "run".into(),
        "-c".into(),
        resolved.into_os_string(),
    ];
    assert!(left_by_the_app(
        &holder("frankenphp", leftover.to_str()),
        &octane,
        &root.path().join("bin"),
        &linked.join("Caddyfile"),
    ));
}

#[test]
fn the_server_starts_on_its_two_ports_and_its_rendered_caddyfile() {
    let root = PathBuf::from("/data");
    let launch = launch(&root);
    let command = launch
        .start_command(Some(OsStr::new("/usr/local/bin:/usr/bin")))
        .expect("command");
    assert_eq!(command.get_program(), root.join("bin/php85/php-cli"));
    assert_eq!(command.get_current_dir(), Some(root.join("shop").as_path()));
    let arguments: Vec<&OsStr> = command.get_args().collect();
    let caddyfile = format!(
        "--caddyfile={}",
        root.join("native-octane/project-1/Caddyfile").display()
    );
    // PHP for Windows has no signal for Octane to subscribe to: the start
    // runs through the launcher there.
    let launcher = launch.launcher();
    let entry = if cfg!(windows) {
        launcher.as_os_str()
    } else {
        OsStr::new("artisan")
    };
    assert_eq!(
        arguments,
        [
            entry,
            OsStr::new("octane:start"),
            OsStr::new("--server=frankenphp"),
            OsStr::new("--host=127.0.0.1"),
            OsStr::new("--port=20010"),
            OsStr::new("--admin-port=20011"),
            OsStr::new(caddyfile.as_str()),
        ]
    );
}

#[test]
fn the_launcher_is_written_in_the_state_directory_of_the_server() {
    let root = tempfile::tempdir().unwrap();
    let launch = launch(root.path());
    launch.write_launcher().expect("written");
    assert_eq!(
        launch.launcher(),
        root.path().join("native-octane/project-1/octane-start.php")
    );
    let written = std::fs::read_to_string(launch.launcher()).unwrap();
    assert_eq!(written, LAUNCHER_SOURCE);
    // Both start commands of Octane come back without their signals.
    assert!(written.contains("extends Laravel\\Octane\\Commands\\StartCommand"));
    assert!(written.contains("extends Laravel\\Octane\\Commands\\StartFrankenPhpCommand"));
    assert_eq!(
        written
            .matches("public function getSubscribedSignals(): array")
            .count(),
        2
    );
}

#[test]
fn the_server_runs_with_the_native_ini_and_its_frankenphp_first_on_the_path() {
    let root = PathBuf::from("/data");
    let launch = launch(&root);
    // Joined with the separator of the platform: `;` on Windows.
    let inherited = std::env::join_paths(["/usr/local/bin", "/usr/bin"]).expect("a PATH");
    let command = launch.start_command(Some(&inherited)).expect("command");
    let environment: std::collections::HashMap<&OsStr, Option<&OsStr>> =
        command.get_envs().collect();
    let path: Vec<PathBuf> =
        std::env::split_paths(environment[OsStr::new("PATH")].expect("a PATH")).collect();
    assert_eq!(
        path,
        [
            root.join("bin/php85/frankenphp"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/bin"),
        ]
    );
    // The ini environment the shim gives the native php of the version.
    for (key, value) in crate::infra::paths::php_ini_env(&root.join("bin/php85")) {
        assert_eq!(
            environment[OsStr::new(key)],
            Some(value.as_os_str()),
            "{key}"
        );
    }
    assert_eq!(
        environment[OsStr::new("XDG_CONFIG_HOME")],
        Some(
            root.join("native-octane/project-1")
                .join("config")
                .as_os_str()
        )
    );
    assert_eq!(
        environment[OsStr::new("XDG_DATA_HOME")],
        Some(
            root.join("native-octane/project-1")
                .join("data")
                .as_os_str()
        )
    );
    // The reload runs with the very same environment.
    let reload = launch.reload_command(Some(&inherited)).expect("reload");
    let reload = reload.as_std();
    assert_eq!(
        reload.get_args().collect::<Vec<_>>(),
        ["artisan", "octane:reload", "--server=frankenphp"].map(OsStr::new)
    );
    assert_eq!(
        reload.get_envs().collect::<Vec<_>>(),
        command.get_envs().collect::<Vec<_>>()
    );
}

#[test]
fn a_port_is_the_servers_only_when_every_listener_is() {
    let in_group = |pid: u32| pid == 40 || pid == 41;
    let holders = |sockets: &[&[u32]]| {
        holders_of(
            Some(sockets.iter().map(|pids| pids.to_vec()).collect()),
            in_group,
        )
    };
    assert_eq!(holders_of(None, in_group), PortHolders::Free);
    assert_eq!(holders(&[]), PortHolders::Free);
    assert_eq!(holders(&[&[]]), PortHolders::Unnamed);
    assert_eq!(holders(&[&[], &[]]), PortHolders::Unnamed);
    assert_eq!(holders(&[&[40]]), PortHolders::Server);
    // The IPv4 and the IPv6 loopback of the port, both the server's.
    assert_eq!(holders(&[&[40], &[40, 41]]), PortHolders::Server);
    // One address of the port is another program's: `localhost` may reach
    // it, so the port is not the server's (#515).
    assert_eq!(holders(&[&[40], &[77]]), PortHolders::Shared);
    assert_eq!(holders(&[&[77]]), PortHolders::Shared);
    assert_eq!(holders(&[&[], &[77]]), PortHolders::Shared);
    // A listener whose holder the OS does not name, beside the server's:
    // it may be another program's, so the port is not yet the server's.
    assert_eq!(holders(&[&[40], &[]]), PortHolders::Unresolved);
}

#[cfg(unix)]
mod supervision {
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
        std::fs::write(&launch.php_binary, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&launch.php_binary, std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let mut port = from;
        let free =
            |port: u16| TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).is_ok();
        while !(free(port) && free(port + 1)) {
            port += 2;
        }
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

    async fn wait_for(
        servers: &NativeOctaneServers,
        id: &str,
        wanted: fn(&NativeOctaneState) -> bool,
    ) {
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
        let foreign = if crate::domain::services::core::port_check::is_ipv6_loopback_bindable() {
            TcpListener::bind("[::1]:0")
        } else {
            TcpListener::bind("127.0.0.2:0")
        }
        .expect("another loopback address");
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
        assert_eq!(port_holders(&group, port), PortHolders::Server);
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
        // Its last line reaches the page, and it stays exited.
        tokio::time::sleep(Duration::from_millis(300)).await;
        match servers.state("project-1") {
            NativeOctaneState::Exited { status, .. } => assert!(status.contains('9'), "{status}"),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_listener_outside_the_server_group_is_not_its_readiness() {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join("child.pid");
        let launch = fake_launch(root.path(), "", 22600);
        // The server only ever listens on its admin port, then exits.
        let listen = listen_line(root.path(), &[launch.admin_port], &marker);
        write_script(
            &launch,
            &format!(
                "{listen}; sleep 2; kill \"$(cat '{}')\"; exit 5",
                marker.display()
            ),
        );
        let servers = NativeOctaneServers::default();
        let starting = {
            let servers = servers.clone();
            let launch = launch.clone();
            tokio::spawn(async move { servers.start(launch).await })
        };
        wait_for(&servers, "project-1", |state| {
            *state == NativeOctaneState::Starting
        })
        .await;
        // Another program takes the server port once it was freed.
        let _taken =
            TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, launch.port)).unwrap();
        let error = starting
            .await
            .unwrap()
            .expect_err("never ready on a port it does not hold");
        assert!(
            matches!(error, ServiceError::NativeOctaneFailed { .. }),
            "{error:?}"
        );
        assert!(matches!(
            servers.state("project-1"),
            NativeOctaneState::Exited { .. }
        ));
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
        std::fs::write(
            &late,
            format!(
                "import os, sys, time\nos.setsid()\nopen('{}', 'w').close()\ntime.sleep(0.5)\nsys.stderr.write('Fatal error: late\\n')\nsys.stderr.flush()\n",
                detached.display()
            ),
        )
        .unwrap();
        write_script(
            &launch,
            &format!(
                "{listen}; while [ ! -e '{}' ]; do sleep 0.05; done; python3 '{}' & while [ ! -e '{}' ]; do sleep 0.05; done; exit 9",
                release.display(),
                late.display(),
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
                Err(_) => from = launch.port + 2,
            }
        };
        let servers = NativeOctaneServers::default();
        let error = servers.start(launch).await.expect_err("the port is taken");
        assert!(
            !matches!(error, ServiceError::NativeOctaneFailed { .. }),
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
}

/// The job object of a Windows server, measured with the programs every
/// Windows has: `cmd.exe` starts `PING.EXE` and exits, as Octane starts
/// FrankenPHP through `cmd.exe`.
#[cfg(windows)]
mod job {
    use std::process::{Command, Stdio};
    use std::time::Duration;

    use super::super::group::Group;

    const PING: &str = r"C:\Windows\System32\PING.EXE";

    /// The PIDs of all live `PING.EXE` processes.
    fn ping_pids() -> Vec<u32> {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
        let mut sys = System::new().expect("process table");
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        );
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
        let mut command =
            Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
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
        let (foreign, port, input) = tokio::time::timeout(Duration::from_secs(20), bind)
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
}

#[cfg(target_os = "linux")]
#[test]
fn only_a_live_process_counts_in_a_stopping_server_group() {
    use super::group::runs_in_group;
    assert!(runs_in_group("4321 (frankenphp) S 1 4300 4300 0 -1", 4300));
    // A command name with spaces and a parenthesis.
    assert!(runs_in_group(
        "4322 (php (artisan) x) R 4300 4300 4300 0",
        4300
    ));
    assert!(!runs_in_group("4323 (frankenphp) Z 1 4300 4300 0", 4300));
    assert!(!runs_in_group("4324 (frankenphp) S 1 4400 4400 0", 4300));
    assert!(!runs_in_group("garbage", 4300));
}

#[test]
fn only_a_server_of_the_app_for_a_project_it_no_longer_knows_is_an_orphan() {
    let bin_dir = Path::new("/data/bin");
    let root = Path::new("/data/native-octane");
    let known: std::collections::HashSet<String> = ["kept".to_string()].into();
    let frankenphp = Path::new("/data/bin/php85/frankenphp/frankenphp");
    let arguments = |id: &str| -> Vec<OsString> {
        vec![
            "frankenphp".into(),
            "run".into(),
            "-c".into(),
            format!("/data/native-octane/{id}/Caddyfile").into(),
        ]
    };
    let orphan = |name: &str, exe: &Path, arguments: &[OsString]| {
        orphan_server_project(
            OsStr::new(name),
            Some(exe),
            arguments,
            bin_dir,
            root,
            &known,
        )
    };
    assert_eq!(
        orphan("frankenphp", frankenphp, &arguments("gone")),
        Some("gone".to_string())
    );
    // A project the app knows frees its server through its own pair.
    assert_eq!(orphan("frankenphp", frankenphp, &arguments("kept")), None);
    // Another FrankenPHP, or another program, is never the app's.
    assert_eq!(
        orphan(
            "frankenphp",
            Path::new("/usr/local/bin/frankenphp"),
            &arguments("gone")
        ),
        None
    );
    assert_eq!(orphan("php", frankenphp, &arguments("gone")), None);
    // A Caddyfile outside the directories of the native servers.
    assert_eq!(
        orphan(
            "frankenphp",
            frankenphp,
            &[
                "frankenphp".into(),
                "run".into(),
                "-c".into(),
                "/srv/site/Caddyfile".into()
            ]
        ),
        None
    );
}
