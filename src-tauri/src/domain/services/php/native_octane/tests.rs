use super::*;
use crate::domain::services::core::port_check::PortUser;

mod caddyfile;
#[cfg(unix)]
mod supervision;

/// The job object of a Windows server, measured with the programs every
/// Windows has: `cmd.exe` starts `PING.EXE` and exits, as Octane starts
/// FrankenPHP through `cmd.exe`.
#[cfg(windows)]
mod job;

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
    assert_eq!(
        environment[OsStr::new("PHP_BINARY")],
        Some(launch.php_binary.as_os_str())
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

#[test]
fn readiness_requires_both_ports_and_excludes_shared_or_unresolved_listeners() {
    use PortHolders::{Free, Server, Shared, Unnamed, Unresolved};
    assert!(ports_ready(8000, 2019, |_| Server));
    assert!(ports_ready(8000, 2019, |_| Unnamed));
    for unavailable in [8000, 2019] {
        for other in [|| Free, || Shared, || Unresolved] {
            assert!(!ports_ready(8000, 2019, |port| if port == unavailable {
                other()
            } else {
                Server
            }));
        }
    }
}
