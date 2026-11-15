//! Installs the Ansible runtime on a remote host.
//!
//! Uses Astral's `uv` because it ships its own Python (sidestepping the target
//! distro's pip / PEP 668 restrictions) and installs as a single static binary.
//! The script is idempotent, so re-provisioning a host is a no-op.

use crate::infra::error::{InfraError, Result};
use crate::infra::ssh::{CommandOutput, SshClient};
use crate::shared::shell::Script;

/// Idempotent shell script: installs `uv` + a pinned `ansible-core` (under
/// `~/.local/bin`) and ensures a system Python is present. Ansible executes its
/// modules with the target's Python even over a local connection, so `python3`
/// (and `python3-apt` for the `apt` module) must exist, minimal images may lack
/// them, while cloud images already ship them (no-op there).
///
/// `ansible-core` is version-pinned for reproducible provisioning (collection and
/// role pins live in `requirements.yml`, the docker SDK pin in
/// `provision-server.yml`). The install runs unconditionally rather than behind a
/// `command -v ansible-playbook` guard: `uv tool install` reinstalls to honor a
/// changed pin, so re-provisioning converges an existing host onto the pinned
/// version instead of keeping whatever was installed first.
///
/// `PW_FILE` holds the path of a 0600 file holding the sudo password (empty
/// when root or passwordless sudo): the `apt` install is the only privileged
/// step here and isn't run through Ansible, so it feeds the password to
/// `sudo -S` directly (never on argv).
const BOOTSTRAP: &str = r#"set -eu
export PATH="$HOME/.local/bin:$PATH"
if ! command -v uv >/dev/null 2>&1; then
  curl -LsSf https://astral.sh/uv/install.sh | sh
  export PATH="$HOME/.local/bin:$PATH"
fi
uv tool install 'ansible-core==2.21.4'
if ! command -v python3 >/dev/null 2>&1; then
  if [ "$(id -u)" = 0 ]; then
    apt-get update
    env DEBIAN_FRONTEND=noninteractive apt-get install -y python3 python3-apt
  elif [ -n "$PW_FILE" ]; then
    sudo -S -p '' apt-get update < "$PW_FILE"
    sudo -S -p '' env DEBIAN_FRONTEND=noninteractive apt-get install -y python3 python3-apt < "$PW_FILE"
  else
    sudo apt-get update
    sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y python3 python3-apt
  fi
fi
ansible-playbook --version
python3 --version
"#;

/// Builds the bootstrap script, wiring in the sudo-password file path (if any).
pub(super) fn bootstrap_script(become_file: Option<&str>) -> Result<Script> {
    let mut script = Script::new();
    script.var("PW_FILE", become_file.unwrap_or(""))?;
    script.line(BOOTSTRAP);
    Ok(script)
}

/// Ensures `ansible-playbook` is available on the remote host, installing the
/// runtime when needed. Idempotent: a no-op when Ansible is already present.
///
/// `become_file` is the path (relative to the connecting user's home) of the
/// sudo-password file used for the `apt` install when not root / not NOPASSWD.
pub async fn ensure_ansible(ssh: &SshClient, become_file: Option<&str>) -> Result<()> {
    let output = ssh.exec(&bootstrap_script(become_file)?).await?;
    if output.success() {
        return Ok(());
    }
    Err(InfraError::Ssh(format!(
        "ansible bootstrap failed (exit {}): {}",
        output.exit_code,
        error_detail(&output)
    )))
}

/// Installs the Galaxy roles and collections listed in
/// `<remote_root>/requirements.yml`. Roles go to `<remote_root>/galaxy_roles`
/// (where `roles_path` in `ansible.cfg` finds them); collections go to the
/// default user path. `ansible-core` bundles no collections, so the ones the
/// roles rely on (e.g. `community.general` for `timezone`, `community.docker`)
/// must be installed explicitly.
pub async fn ensure_roles(ssh: &SshClient, remote_root: &str) -> Result<()> {
    let output = ssh.exec(&roles_script(remote_root)?).await?;
    if output.success() {
        return Ok(());
    }
    Err(InfraError::Ssh(format!(
        "ansible-galaxy install failed (exit {}): {}",
        output.exit_code,
        error_detail(&output)
    )))
}

/// Installs the requirements of the bundle at `ANSIBLE_ROOT`.
const ROLES: &str = r#"cd "$ANSIBLE_ROOT" &&
export PATH="$HOME/.local/bin:$PATH" &&
ansible-galaxy role install -r requirements.yml --roles-path galaxy_roles &&
ansible-galaxy collection install -r requirements.yml"#;

pub(super) fn roles_script(remote_root: &str) -> Result<Script> {
    let mut script = Script::new();
    script.var("ANSIBLE_ROOT", remote_root)?;
    script.line(ROLES);
    Ok(script)
}

/// Picks the most informative output stream for an error message. Piped
/// installers (`curl | sh`) often report failures on stdout, so fall back to it
/// when stderr is empty.
fn error_detail(output: &CommandOutput) -> &str {
    if output.stderr.trim().is_empty() {
        output.stdout.trim()
    } else {
        output.stderr.trim()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_installs_uv_and_pinned_ansible_core() {
        assert!(BOOTSTRAP.contains("astral.sh/uv/install.sh"));
        assert!(BOOTSTRAP.contains("uv tool install 'ansible-core==2.21.4'"));
        assert!(BOOTSTRAP.contains("ansible-playbook --version"));
    }

    #[test]
    fn bootstrap_is_guarded_for_idempotency() {
        // uv and the system Python stay behind `command -v` guards; ansible-core
        // is installed unconditionally so `uv tool install` can converge the host
        // onto the pinned version on re-provision.
        assert!(BOOTSTRAP.contains("command -v uv"));
        assert!(BOOTSTRAP.contains("command -v python3"));
        assert!(!BOOTSTRAP.contains("command -v ansible-playbook >"));
    }

    #[test]
    fn bootstrap_ensures_system_python() {
        assert!(BOOTSTRAP.contains("apt-get install -y python3 python3-apt"));
    }

    #[test]
    fn the_password_file_feeds_sudo_on_stdin() {
        assert!(BOOTSTRAP.contains(r#"sudo -S -p '' apt-get update < "$PW_FILE""#));
    }

    #[cfg(unix)]
    fn which(tool: &str) -> std::path::PathBuf {
        ["/usr/bin", "/bin"]
            .iter()
            .map(|dir| std::path::Path::new(dir).join(tool))
            .find(|path| path.exists())
            .unwrap_or_else(|| panic!("{tool} not found"))
    }

    /// The password file reaches `sudo` as one word, whatever its path holds.
    #[cfg(unix)]
    #[test]
    fn the_password_file_reaches_sudo_intact() {
        use crate::shared::test_exec::write_executable;
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        // `uv`, `ansible-playbook` and `id` answer, `python3` is absent and
        // `sudo` prints the file it reads.
        for (name, body) in [
            ("uv", "exit 0"),
            ("ansible-playbook", "exit 0"),
            ("id", "echo 1000"),
            ("sudo", "cat; echo"),
        ] {
            write_executable(&bin.join(name), &format!("#!/bin/sh\n{body}\n"), 0o700);
        }
        // The login shell, the launcher and the fake `sudo` need these.
        for tool in ["sh", "dd", "cat"] {
            let real = which(tool);
            std::os::unix::fs::symlink(real, bin.join(tool)).unwrap();
        }
        let file = home.path().join("it's $(touch WITNESS)");
        std::fs::write(&file, "secret").unwrap();
        let script = bootstrap_script(Some(file.to_str().unwrap())).unwrap();
        // Only the fake tools and the shell builtins are on PATH, so the
        // missing `python3` takes the sudo branch.
        let output = crate::infra::ssh::run_like_a_server(&script, b"", |command| {
            command
                .current_dir(home.path())
                .env("HOME", home.path())
                .env("PATH", &bin);
        });
        assert!(!output.status.success(), "python3 --version must fail");
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "secret\nsecret\n"
        );
        assert!(!home.path().join("WITNESS").exists());
    }
}
