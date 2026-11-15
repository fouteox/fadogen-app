//! The elevated command of the Linux trust store setup, composed apart from
//! the Linux-only system calls so it is tested on every Unix host.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

use crate::shared::shell::{NulInValue, Script};

#[derive(Debug, Clone, Copy)]
pub(super) enum Distro {
    Debian,
    Fedora,
    Arch,
    Unknown,
}

impl Distro {
    /// The command that rebuilds this distribution's trust database.
    fn update(self) -> &'static str {
        match self {
            Self::Debian | Self::Unknown => "update-ca-certificates",
            Self::Fedora => "update-ca-trust extract",
            Self::Arch => "trust extract-compat",
        }
    }
}

/// The arguments given to `pkexec`: a root `sh -c` that copies the
/// certificate into the trust store, updates the trust database, and sets
/// `cap_net_bind_service` on Caddy when `caddy_binary` is given.
///
/// The paths are variables of the script, `CERTIFICATE`, `DESTINATION` and
/// `CADDY`, so none of them is ever read by the root shell as code.
pub(super) fn pkexec_args(
    distro: Distro,
    certificate: &Path,
    destination: &Path,
    caddy_binary: Option<&Path>,
) -> Result<Vec<OsString>, NulInValue> {
    let mut script = Script::new();
    script
        .var("CERTIFICATE", certificate.as_os_str().as_bytes())?
        .var("DESTINATION", destination.as_os_str().as_bytes())?
        .line("set -e")
        .line("cp \"$CERTIFICATE\" \"$DESTINATION\"")
        .line(distro.update());
    if let Some(caddy) = caddy_binary {
        script
            .var("CADDY", caddy.as_os_str().as_bytes())?
            .line("setcap cap_net_bind_service=+ep \"$CADDY\"");
    }
    Ok(vec![
        OsString::from("sh"),
        OsString::from("-c"),
        OsString::from_vec(script.render()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    const TOOLS: [&str; 5] = [
        "cp",
        "setcap",
        "update-ca-certificates",
        "update-ca-trust",
        "trust",
    ];
    const DESTINATION: &str = "/usr/local/share/ca-certificates/fadogen-local.crt";

    /// Fake tools, each recording its arguments NUL-separated in `<name>.log`.
    struct FakeTools {
        dir: tempfile::TempDir,
    }

    impl FakeTools {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            for tool in TOOLS {
                let path = dir.path().join(tool);
                crate::shared::test_exec::write_executable(
                    &path,
                    "#!/bin/sh\n: >> \"$0.log\"\nfor arg do printf '%s\\0' \"$arg\" >> \"$0.log\"; done\n",
                    0o755,
                );
            }
            Self { dir }
        }

        /// Runs the composed command with a real `sh` in place of `pkexec`,
        /// the fake tools first on the `PATH`, from `cwd`.
        fn run(&self, args: &[OsString], cwd: &Path) {
            let path = std::env::join_paths(
                std::iter::once(self.dir.path().to_path_buf())
                    .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
            )
            .unwrap();
            let status = Command::new(&args[0])
                .args(&args[1..])
                .env("PATH", path)
                .env("HOME", "/home/elsewhere")
                .current_dir(cwd)
                .status()
                .unwrap();
            assert!(status.success());
        }

        /// The arguments of each call to `tool`, `None` when it never ran.
        fn calls(&self, tool: &str) -> Option<Vec<String>> {
            let log = std::fs::read_to_string(self.dir.path().join(format!("{tool}.log"))).ok()?;
            Some(log.split_terminator('\0').map(str::to_string).collect())
        }
    }

    /// A directory whose name carries an apostrophe, a space, `$HOME` and a
    /// command substitution that would create `witness` in the working directory.
    fn hostile_dir(base: &Path) -> PathBuf {
        base.join("o'brien $HOME $(touch witness)")
    }

    #[test]
    fn hostile_paths_reach_cp_and_setcap_intact_and_run_nothing() {
        let tools = FakeTools::new();
        let cwd = tempfile::tempdir().unwrap();
        let certificate = hostile_dir(cwd.path()).join("root.crt");
        let caddy = hostile_dir(cwd.path()).join("caddy");

        tools.run(
            &pkexec_args(
                Distro::Debian,
                &certificate,
                Path::new(DESTINATION),
                Some(&caddy),
            )
            .unwrap(),
            cwd.path(),
        );

        assert_eq!(
            tools.calls("cp"),
            Some(vec![
                certificate.to_str().unwrap().to_string(),
                DESTINATION.to_string()
            ])
        );
        assert_eq!(
            tools.calls("setcap"),
            Some(vec![
                "cap_net_bind_service=+ep".to_string(),
                caddy.to_str().unwrap().to_string()
            ])
        );
        assert!(!cwd.path().join("witness").exists());
    }

    #[test]
    fn each_distro_updates_its_trust_store_and_setcap_only_runs_when_asked() {
        for (distro, update_tool, update_args) in [
            (Distro::Debian, "update-ca-certificates", vec![]),
            (Distro::Unknown, "update-ca-certificates", vec![]),
            (
                Distro::Fedora,
                "update-ca-trust",
                vec!["extract".to_string()],
            ),
            (Distro::Arch, "trust", vec!["extract-compat".to_string()]),
        ] {
            let tools = FakeTools::new();
            let cwd = tempfile::tempdir().unwrap();
            let certificate = hostile_dir(cwd.path()).join("root.crt");

            tools.run(
                &pkexec_args(distro, &certificate, Path::new(DESTINATION), None).unwrap(),
                cwd.path(),
            );

            assert_eq!(
                tools.calls("cp"),
                Some(vec![
                    certificate.to_str().unwrap().to_string(),
                    DESTINATION.to_string()
                ]),
                "{distro:?}"
            );
            assert_eq!(tools.calls(update_tool), Some(update_args), "{distro:?}");
            assert_eq!(tools.calls("setcap"), None, "{distro:?}");
            assert!(!cwd.path().join("witness").exists(), "{distro:?}");
        }
    }
}
