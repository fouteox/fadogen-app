//! The elevated command of the Linux trust store setup, composed apart from
//! the Linux-only system calls so it is tested on every Unix host.

use std::ffi::OsString;
use std::path::Path;

#[derive(Debug, Clone, Copy)]
pub(super) enum Distro {
    Debian,
    Fedora,
    Arch,
    Unknown,
}

/// Both scripts for one trust update command, without and with `setcap`.
/// The paths only ever arrive as positional parameters, so none of them is
/// read by the shell as code: `$1` the certificate, `$2` its destination in
/// the trust store, `$3` the Caddy binary.
macro_rules! scripts {
    ($update:literal) => {
        [
            concat!(r#"cp "$1" "$2" && "#, $update),
            concat!(
                r#"cp "$1" "$2" && "#,
                $update,
                r#" && setcap cap_net_bind_service=+ep "$3""#
            ),
        ]
    };
}

impl Distro {
    fn scripts(self) -> [&'static str; 2] {
        match self {
            Self::Debian | Self::Unknown => scripts!("update-ca-certificates"),
            Self::Fedora => scripts!("update-ca-trust extract"),
            Self::Arch => scripts!("trust extract-compat"),
        }
    }
}

/// The arguments given to `pkexec`: copy the certificate into the trust store,
/// update the trust database, and set `cap_net_bind_service` on Caddy when
/// `caddy_binary` is given.
pub(super) fn pkexec_args(
    distro: Distro,
    certificate: &Path,
    destination: &Path,
    caddy_binary: Option<&Path>,
) -> Vec<OsString> {
    let [copy_and_update, with_setcap] = distro.scripts();
    let script = if caddy_binary.is_some() {
        with_setcap
    } else {
        copy_and_update
    };
    // The `sh` after the script is `$0`, the paths follow as `$1` onwards.
    ["sh", "-c", script, "sh"]
        .into_iter()
        .map(OsString::from)
        .chain(
            [Some(certificate), Some(destination), caddy_binary]
                .into_iter()
                .flatten()
                .map(OsString::from),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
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
                std::fs::write(
                    &path,
                    "#!/bin/sh\n: >> \"$0.log\"\nfor arg do printf '%s\\0' \"$arg\" >> \"$0.log\"; done\n",
                )
                .unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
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
            ),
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
                &pkexec_args(distro, &certificate, Path::new(DESTINATION), None),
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
