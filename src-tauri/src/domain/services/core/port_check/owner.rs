use super::PortUser;

#[derive(Debug, PartialEq)]
pub(super) enum Owner {
    Engine(&'static str),
    Service(&'static str, String),
}

pub(super) fn identify(user: &PortUser) -> Option<Owner> {
    if user.pid == 0 {
        return None;
    }
    let path = user
        .exe_path
        .as_ref()
        .and_then(|p| p.to_str())
        .unwrap_or_default();
    if let Some(engine) = forwarder(path) {
        return Some(Owner::Engine(engine));
    }
    // Lima may delegate port forwarding to an ssh child.
    if matches!(path, "/usr/bin/ssh" | "/bin/ssh") || path.ends_with("/limactl") {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        if let Ok(mut sys) = System::new() {
            let mut pid = Pid::from_u32(user.pid);
            for _ in 0..3 {
                sys.refresh_processes_specifics(
                    ProcessesToUpdate::Some(&[pid]),
                    true,
                    ProcessRefreshKind::nothing()
                        .with_exe(UpdateKind::Always)
                        .with_cmd(UpdateKind::Always),
                );
                let Some(process) = sys.process(pid) else {
                    break;
                };
                let exe = process.exe().and_then(|p| p.to_str()).unwrap_or_default();
                if let Some(engine) = forwarder(exe) {
                    return Some(Owner::Engine(engine));
                }
                if exe.ends_with("/limactl")
                    && process
                        .cmd()
                        .iter()
                        .any(|arg| arg.to_string_lossy().contains("/.colima/_lima/"))
                {
                    return Some(Owner::Engine("Colima"));
                }
                let Some(parent) = process.parent() else {
                    break;
                };
                pid = parent;
            }
        }
    }
    #[cfg(windows)]
    {
        windows_service(path, user.pid, &super::running_services())
    }
    #[cfg(not(windows))]
    {
        if let Some(owner) = brew(path) {
            return Some(owner);
        }
        #[cfg(target_os = "linux")]
        if let Ok(groups) = std::fs::read_to_string(format!("/proc/{}/cgroup", user.pid)) {
            return systemd(&groups);
        }
        None
    }
}

fn forwarder(path: &str) -> Option<&'static str> {
    let path = path.replace('\\', "/").to_ascii_lowercase();
    let name = path.rsplit('/').next()?;
    match name {
        "com.docker.backend" | "com.docker.backend.exe" | "com.docker.vpnkit" | "vpnkit"
            if path.contains("/docker.app/contents/")
                || path.contains("/docker/docker/")
                || path.starts_with("/opt/docker-desktop/") =>
        {
            Some("Docker Desktop")
        }
        "orbstack" | "orb" | "orbhelper" | "orbstack helper"
            if path.contains("/orbstack.app/contents/") =>
        {
            Some("OrbStack")
        }
        "colima" if path.ends_with("/bin/colima") => Some("Colima"),
        "limactl" | "host-switch.exe" | "wsl-proxy.exe" | "rancher desktop"
            if path.contains("/rancher desktop.app/contents/")
                || path.contains("/rancher desktop/") =>
        {
            Some("Rancher Desktop")
        }
        _ => None,
    }
}

#[cfg(any(not(windows), test))]
fn brew(path: &str) -> Option<Owner> {
    let (formula, _) = [
        "/opt/homebrew/Cellar/",
        "/usr/local/Cellar/",
        "/home/linuxbrew/.linuxbrew/Cellar/",
    ]
    .iter()
    .find_map(|prefix| path.strip_prefix(prefix))?
    .split_once('/')?;
    if !safe_name(formula) {
        return None;
    }
    Some(Owner::Service(
        "Homebrew",
        format!("brew services stop {formula}"),
    ))
}

#[cfg(any(not(windows), test))]
fn safe_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"@._+-".contains(&c))
}

#[cfg(any(target_os = "linux", test))]
fn systemd(groups: &str) -> Option<Owner> {
    let path = groups.lines().find_map(|line| {
        line.strip_prefix("0::")
            .or_else(|| line.split_once(":name=systemd:").map(|(_, path)| path))
    })?;
    let unit = path.rsplit('/').next()?;
    if !unit.ends_with(".service") || !safe_name(unit) {
        return None;
    }
    let command = if path.starts_with("/system.slice/") {
        "sudo systemctl"
    } else if path.starts_with("/user.slice/") && path.contains(".service/") {
        "systemctl --user"
    } else {
        return None;
    };
    Some(Owner::Service(
        "systemd",
        format!("{command} disable --now {unit}"),
    ))
}

#[cfg(any(windows, test))]
fn windows_service(path: &str, pid: u32, services: &[(u32, String)]) -> Option<Owner> {
    let mut matches = services.iter().filter(|(id, _)| *id == pid);
    let (_, name) = matches.next()?;
    // A shared service host does not identify which service opened the socket.
    if matches.next().is_some()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b" .@$_+-".contains(&c))
    {
        return None;
    }
    let path = path.replace('\\', "/").to_ascii_lowercase();
    let owner = if path.starts_with("c:/programdata/chocolatey/lib/") {
        "Chocolatey"
    } else if path.contains("/scoop/apps/") {
        "Scoop"
    } else {
        "Windows"
    };
    Some(Owner::Service(
        owner,
        format!("Stop-Service '{name}'; Set-Service '{name}' -StartupType Manual"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_ports_report_the_lookup_command_and_unknown_pids_stay_generic() {
        use super::super::{ServiceError, port_in_use};
        let mut user = PortUser {
            port: 3306,
            pid: 812,
            process_name: "com.docker.backend".into(),
            exe_path: Some("/Applications/Docker.app/Contents/MacOS/com.docker.backend".into()),
        };
        assert!(
            matches!(port_in_use(&user), ServiceError::PortPublished {service:"Docker Desktop",command,..} if command == "docker ps --filter publish=3306")
        );
        user.pid = 0;
        user.exe_path = None;
        assert!(matches!(
            port_in_use(&user),
            ServiceError::PortInUse { port: 3306, .. }
        ));
    }

    #[test]
    fn cellar_preserves_the_versioned_formula() {
        for prefix in ["/opt/homebrew", "/usr/local", "/home/linuxbrew/.linuxbrew"] {
            assert_eq!(
                brew(&format!("{prefix}/Cellar/mysql@8.4/8.4.1/bin/mysqld")),
                Some(Owner::Service(
                    "Homebrew",
                    "brew services stop mysql@8.4".into()
                ))
            );
        }
        assert_eq!(brew("/tmp/Cellar/mysql/bin/mysqld"), None);
        assert_eq!(brew("/usr/local/Cellar/mysql;echo/bin/mysqld"), None);
    }

    #[test]
    fn forwarders_need_a_matching_installation() {
        for (path, engine) in [
            (
                "/Applications/Docker.app/Contents/MacOS/com.docker.backend",
                "Docker Desktop",
            ),
            (
                r"C:\Program Files\Docker\Docker\resources\com.docker.backend.exe",
                "Docker Desktop",
            ),
            (
                "/Applications/OrbStack.app/Contents/MacOS/OrbStack",
                "OrbStack",
            ),
            ("/opt/homebrew/Cellar/colima/0.8/bin/colima", "Colima"),
            (
                "/Applications/Rancher Desktop.app/Contents/Resources/resources/darwin/lima/bin/limactl",
                "Rancher Desktop",
            ),
        ] {
            assert_eq!(forwarder(path), Some(engine));
        }
        assert_eq!(forwarder("/usr/bin/limactl"), None);
        assert_eq!(forwarder("/tmp/com.docker.backend"), None);
    }

    #[test]
    fn systemd_selects_the_right_manager_and_skips_scopes() {
        assert_eq!(
            systemd("0::/system.slice/mysql.service\n"),
            Some(Owner::Service(
                "systemd",
                "sudo systemctl disable --now mysql.service".into()
            ))
        );
        assert_eq!(
            systemd("0::/user.slice/user-501.slice/user@501.service/app.slice/redis.service"),
            Some(Owner::Service(
                "systemd",
                "systemctl --user disable --now redis.service".into()
            ))
        );
        assert_eq!(
            systemd("0::/user.slice/user-501.slice/user@501.service/app.slice/terminal.scope"),
            None
        );
        assert_eq!(systemd("0::/system.slice/--bad.service"), None);
    }

    #[test]
    fn only_a_unique_service_pid_identifies_the_windows_service() {
        let mut services = vec![(125, "MySQL80".into()), (321, "Other".into())];
        for (path, owner) in [
            (
                r"C:\ProgramData\chocolatey\lib\mysql\mysqld.exe",
                "Chocolatey",
            ),
            (r"C:\Users\me\scoop\apps\mysql\current\mysqld.exe", "Scoop"),
            ("", "Windows"),
        ] {
            assert_eq!(
                windows_service(path, 125, &services),
                Some(Owner::Service(
                    owner,
                    "Stop-Service 'MySQL80'; Set-Service 'MySQL80' -StartupType Manual".into()
                ))
            );
        }
        assert_eq!(windows_service("", 222, &services), None);
        services.push((125, "Shared".into()));
        assert_eq!(windows_service("", 125, &services), None);
    }
}
