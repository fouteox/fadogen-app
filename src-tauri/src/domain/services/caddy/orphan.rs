//! Recognition of a Caddy the app launched in an earlier run.
//!
//! An app that dies without its shutdown leaves its Caddy running, and that
//! Caddy keeps port 80. The socket table does not always name it: under Linux
//! the binary carries `cap_net_bind_service` as a file capability, which makes
//! the process non dumpable, so its `/proc/<pid>/fd` belongs to root and the
//! listening socket maps to no PID. Its command line stays readable, and names
//! the Caddyfile of the app: that is how the app recognizes its own Caddy.

use std::ffi::OsString;
use std::path::Path;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// Whether a process is a Caddy serving `caddyfile`: its name starts with
/// `caddy`, `caddy.exe` under Windows, and its arguments hold
/// `--config <caddyfile>`, as the start of the Proxy local writes them.
pub(super) fn is_own_caddy(name: &str, cmd: &[OsString], caddyfile: &Path) -> bool {
    name.to_lowercase().starts_with("caddy")
        && cmd
            .windows(2)
            .any(|pair| pair[0] == "--config" && Path::new(&pair[1]) == caddyfile)
}

/// The PIDs of the processes that serve `caddyfile` with Caddy, threads left
/// out. The process running this code is never one of them.
pub(super) fn own_caddy_pids(caddyfile: &Path) -> Result<Vec<u32>, sysinfo::Error> {
    let mut sys = System::new()?;
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let me = std::process::id();
    let mut pids: Vec<u32> = sys
        .processes()
        .iter()
        .filter(|(pid, process)| {
            pid.as_u32() != me
                && process.thread_kind().is_none()
                && is_own_caddy(&process.name().to_string_lossy(), process.cmd(), caddyfile)
        })
        .map(|(pid, _)| pid.as_u32())
        .collect();
    pids.sort_unstable();
    Ok(pids)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    const CADDYFILE: &str = "/home/u/.local/share/fadogen/config/caddy/Caddyfile";

    #[test]
    fn the_caddy_of_the_app_is_recognized() {
        let cmd = args(&[
            "/home/u/.local/share/fadogen/bin/caddy",
            "run",
            "--config",
            CADDYFILE,
            "--adapter",
            "caddyfile",
        ]);

        assert!(is_own_caddy("caddy", &cmd, Path::new(CADDYFILE)));
        assert!(is_own_caddy("caddy.exe", &cmd, Path::new(CADDYFILE)));
    }

    #[test]
    fn a_caddy_serving_another_caddyfile_is_foreign() {
        let cmd = args(&["caddy", "run", "--config", "/etc/caddy/Caddyfile"]);

        assert!(!is_own_caddy("caddy", &cmd, Path::new(CADDYFILE)));
    }

    #[test]
    fn a_caddy_without_a_config_is_foreign() {
        let cmd = args(&["caddy", "file-server", "--listen", ":80", CADDYFILE]);

        assert!(!is_own_caddy("caddy", &cmd, Path::new(CADDYFILE)));
    }

    #[test]
    fn another_program_naming_the_caddyfile_is_foreign() {
        let cmd = args(&["vim", "--config", CADDYFILE]);

        assert!(!is_own_caddy("vim", &cmd, Path::new(CADDYFILE)));
    }

    #[test]
    fn the_config_flag_must_name_the_caddyfile_itself() {
        let cmd = args(&["caddy", "run", "--config", &format!("{CADDYFILE}.bak")]);

        assert!(!is_own_caddy("caddy", &cmd, Path::new(CADDYFILE)));
    }

    /// A live process named `caddy`, here a copy of `sh` that sleeps, is found
    /// by the Caddyfile its arguments name, and only by that one.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_live_caddy_is_found_by_its_caddyfile() {
        let dir = tempfile::tempdir().expect("temp dir");
        let fake = dir.path().join("caddy");
        // Copied by a child process, for the reason `shared::test_exec`
        // gives: a write descriptor held here would make the exec race
        // `ETXTBSY` against a fork of another test thread.
        let copied = std::process::Command::new("cp")
            .arg("/bin/sh")
            .arg(&fake)
            .status()
            .expect("run cp");
        assert!(copied.success());
        let caddyfile = dir.path().join("Caddyfile");
        let spawn = |config: &Path| {
            std::process::Command::new(&fake)
                // `; :` keeps the shell alive instead of exec'ing sleep.
                .args(["-c", "sleep 30; :", "caddy", "run", "--config"])
                .arg(config)
                .spawn()
                .expect("spawn the fake caddy")
        };
        let mut ours = spawn(&caddyfile);
        let mut foreign = spawn(&dir.path().join("Other"));

        let found = own_caddy_pids(&caddyfile).expect("the process table is readable");
        let _ = ours.kill();
        let _ = foreign.kill();
        let _ = ours.wait();
        let _ = foreign.wait();

        assert_eq!(found, vec![ours.id()]);
    }
}
