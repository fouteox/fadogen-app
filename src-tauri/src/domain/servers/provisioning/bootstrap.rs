//! Installs the Ansible runtime on a remote host.
//!
//! Uses Astral's `uv` because it ships its own Python (sidestepping the target
//! distro's pip / PEP 668 restrictions) and installs as a single static binary.
//! The script is idempotent, so re-provisioning a host is a no-op.

use crate::infra::error::{InfraError, Result};
use crate::infra::ssh::{CommandOutput, SshClient};
use crate::shared::shell::shell_quote;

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
/// `__PW_FILE__` is replaced by the path of a 0600 file holding the sudo
/// password (empty when root or passwordless sudo): the `apt` install is the
/// only privileged step here and isn't run through Ansible, so it feeds the
/// password to `sudo -S` directly (never on argv).
const BOOTSTRAP_TEMPLATE: &str = r#"set -eu
export PATH="$HOME/.local/bin:$PATH"
PW_FILE=__PW_FILE__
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
pub(super) fn bootstrap_script(become_file: Option<&str>) -> String {
    BOOTSTRAP_TEMPLATE.replace("__PW_FILE__", &shell_quote(become_file.unwrap_or("")))
}

/// Ensures `ansible-playbook` is available on the remote host, installing the
/// runtime when needed. Idempotent: a no-op when Ansible is already present.
///
/// `become_file` is the path (relative to the connecting user's home) of the
/// sudo-password file used for the `apt` install when not root / not NOPASSWD.
pub async fn ensure_ansible(ssh: &SshClient, become_file: Option<&str>) -> Result<()> {
    let output = ssh.exec(&bootstrap_script(become_file)).await?;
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
    let command = roles_command(remote_root);
    let output = ssh.exec(&command).await?;
    if output.success() {
        return Ok(());
    }
    Err(InfraError::Ssh(format!(
        "ansible-galaxy install failed (exit {}): {}",
        output.exit_code,
        error_detail(&output)
    )))
}

pub(super) fn roles_command(remote_root: &str) -> String {
    format!(
        "cd {} && export PATH=\"$HOME/.local/bin:$PATH\" \
         && ansible-galaxy role install -r requirements.yml --roles-path galaxy_roles \
         && ansible-galaxy collection install -r requirements.yml",
        shell_quote(remote_root)
    )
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
    fn bootstrap_script_installs_uv_and_pinned_ansible_core() {
        let script = bootstrap_script(None);
        assert!(script.contains("astral.sh/uv/install.sh"));
        assert!(script.contains("uv tool install 'ansible-core==2.21.4'"));
        assert!(script.contains("ansible-playbook --version"));
    }

    #[test]
    fn bootstrap_script_is_guarded_for_idempotency() {
        // uv and the system Python stay behind `command -v` guards; ansible-core
        // is installed unconditionally so `uv tool install` can converge the host
        // onto the pinned version on re-provision.
        let script = bootstrap_script(None);
        assert!(script.contains("command -v uv"));
        assert!(script.contains("command -v python3"));
        assert!(!script.contains("command -v ansible-playbook >"));
    }

    #[test]
    fn bootstrap_script_ensures_system_python() {
        assert!(bootstrap_script(None).contains("apt-get install -y python3 python3-apt"));
    }

    #[test]
    fn bootstrap_script_without_password_leaves_pw_file_empty() {
        assert!(bootstrap_script(None).contains("PW_FILE=''"));
    }

    #[test]
    fn bootstrap_script_with_password_uses_sudo_stdin() {
        let script = bootstrap_script(Some(".fadogen/ansible/.become-pass"));
        assert!(script.contains("PW_FILE='.fadogen/ansible/.become-pass'"));
        assert!(script.contains(r#"sudo -S -p '' apt-get update < "$PW_FILE""#));
    }
}
