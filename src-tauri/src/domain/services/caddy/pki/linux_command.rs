//! The elevated command of the Linux trust store setup, composed apart from
//! the Linux-only system calls so it is tested on every Unix host.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

use crate::shared::shell::{NulInValue, Script, shell_quote};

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

/// The same gestures as [`pkexec_args`], as one line the user can run
/// through `sudo` in a terminal where no `pkexec` exists: each path is quoted
/// for the shell, and each gesture runs only when the previous succeeded.
pub(super) fn sudo_command(
    distro: Distro,
    certificate: &Path,
    destination: &Path,
    caddy_binary: Option<&Path>,
) -> String {
    let mut gestures = vec![
        format!("sudo cp {} {}", quote(certificate), quote(destination)),
        format!("sudo {}", distro.update()),
    ];
    if let Some(caddy) = caddy_binary {
        gestures.push(format!(
            "sudo setcap cap_net_bind_service=+ep {}",
            quote(caddy)
        ));
    }
    gestures.join(" && ")
}

/// One shell word that names `path` byte for byte, written as text: the
/// valid UTF-8 runs are single-quoted, and each byte that is not UTF-8 is
/// written by `printf` from its octal code, which a POSIX shell, bash, zsh
/// and fish all read as that byte.
fn quote(path: &Path) -> String {
    let mut word = String::new();
    for chunk in path.as_os_str().as_bytes().utf8_chunks() {
        if !chunk.valid().is_empty() {
            word.push_str(&shell_quote(chunk.valid()));
        }
        for byte in chunk.invalid() {
            word.push_str(&format!("\"$(printf '\\{byte:03o}')\""));
        }
    }
    if word.is_empty() {
        word.push_str("''");
    }
    word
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
            // A `sudo` that runs its command as the user, the way the user's
            // own would once authorized.
            crate::shared::test_exec::write_executable(
                &dir.path().join("sudo"),
                "#!/bin/sh\nexec \"$@\"\n",
                0o755,
            );
            Self { dir }
        }

        /// Runs the composed command with a real `sh` in place of `pkexec`,
        /// the fake tools first on the `PATH`, from `cwd`. The `sudo` line
        /// runs as `sh -c` would run it from a terminal.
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

        /// The arguments of each call to `tool` as the bytes it received.
        fn raw_calls(&self, tool: &str) -> Option<Vec<Vec<u8>>> {
            let log = std::fs::read(self.dir.path().join(format!("{tool}.log"))).ok()?;
            let arguments = log.iter().filter(|&&byte| byte == 0).count();
            Some(
                log.split(|&byte| byte == 0)
                    .take(arguments)
                    .map(<[u8]>::to_vec)
                    .collect(),
            )
        }
    }

    /// A directory whose name carries an apostrophe, a space, `$HOME` and a
    /// command substitution that would create `witness` in the working directory.
    fn hostile_dir(base: &Path) -> PathBuf {
        base.join("o'brien $HOME $(touch witness)")
    }

    /// The two renderings of the elevated gestures, as the commands that
    /// run them.
    fn renderings(
        distro: Distro,
        certificate: &Path,
        caddy: Option<&Path>,
    ) -> [(&'static str, Vec<OsString>); 2] {
        [
            (
                "pkexec",
                pkexec_args(distro, certificate, Path::new(DESTINATION), caddy).unwrap(),
            ),
            (
                "sudo",
                vec![
                    "sh".into(),
                    "-c".into(),
                    sudo_command(distro, certificate, Path::new(DESTINATION), caddy).into(),
                ],
            ),
        ]
    }

    #[test]
    fn hostile_paths_reach_cp_and_setcap_intact_and_run_nothing() {
        let probe = tempfile::tempdir().unwrap();
        let certificate = hostile_dir(probe.path()).join("root.crt");
        let caddy = hostile_dir(probe.path()).join("caddy");
        for (rendering, command) in renderings(Distro::Debian, &certificate, Some(&caddy)) {
            let tools = FakeTools::new();
            let cwd = tempfile::tempdir().unwrap();

            tools.run(&command, cwd.path());

            assert_eq!(
                tools.calls("cp"),
                Some(vec![
                    certificate.to_str().unwrap().to_string(),
                    DESTINATION.to_string()
                ]),
                "{rendering}"
            );
            assert_eq!(
                tools.calls("setcap"),
                Some(vec![
                    "cap_net_bind_service=+ep".to_string(),
                    caddy.to_str().unwrap().to_string()
                ]),
                "{rendering}"
            );
            assert!(!cwd.path().join("witness").exists(), "{rendering}");
        }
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
            let probe = tempfile::tempdir().unwrap();
            let certificate = hostile_dir(probe.path()).join("root.crt");
            for (rendering, command) in renderings(distro, &certificate, None) {
                let tools = FakeTools::new();
                let cwd = tempfile::tempdir().unwrap();

                tools.run(&command, cwd.path());

                assert_eq!(
                    tools.calls("cp"),
                    Some(vec![
                        certificate.to_str().unwrap().to_string(),
                        DESTINATION.to_string()
                    ]),
                    "{distro:?} {rendering}"
                );
                assert_eq!(
                    tools.calls(update_tool),
                    Some(update_args.clone()),
                    "{distro:?} {rendering}"
                );
                assert_eq!(tools.calls("setcap"), None, "{distro:?} {rendering}");
                assert!(
                    !cwd.path().join("witness").exists(),
                    "{distro:?} {rendering}"
                );
            }
        }
    }

    #[test]
    fn paths_that_are_not_utf8_reach_cp_and_setcap_byte_for_byte() {
        let probe = tempfile::tempdir().unwrap();
        let hostile = hostile_dir(probe.path());
        let mut name = hostile.into_os_string().into_vec();
        name.extend_from_slice(b"/caf\xe9 \xff\xfe'x");
        let base = PathBuf::from(OsString::from_vec(name));
        let certificate = base.join("root.crt");
        let caddy = base.join("caddy");
        for (rendering, command) in renderings(Distro::Debian, &certificate, Some(&caddy)) {
            let tools = FakeTools::new();
            let cwd = tempfile::tempdir().unwrap();

            tools.run(&command, cwd.path());

            assert_eq!(
                tools.raw_calls("cp"),
                Some(vec![
                    certificate.as_os_str().as_bytes().to_vec(),
                    DESTINATION.as_bytes().to_vec()
                ]),
                "{rendering}"
            );
            assert_eq!(
                tools.raw_calls("setcap"),
                Some(vec![
                    b"cap_net_bind_service=+ep".to_vec(),
                    caddy.as_os_str().as_bytes().to_vec()
                ]),
                "{rendering}"
            );
            assert!(!cwd.path().join("witness").exists(), "{rendering}");
        }
    }

    #[test]
    fn the_sudo_line_reads_as_the_gestures_it_runs() {
        assert_eq!(
            sudo_command(
                Distro::Fedora,
                Path::new("/home/dev/.local/share/fadogen/caddy/root.crt"),
                Path::new("/etc/pki/ca-trust/source/anchors/fadogen-local.crt"),
                Some(Path::new("/home/dev/.local/share/fadogen/bin/caddy")),
            ),
            "sudo cp '/home/dev/.local/share/fadogen/caddy/root.crt' \
             '/etc/pki/ca-trust/source/anchors/fadogen-local.crt' \
             && sudo update-ca-trust extract \
             && sudo setcap cap_net_bind_service=+ep '/home/dev/.local/share/fadogen/bin/caddy'"
        );
    }
}
