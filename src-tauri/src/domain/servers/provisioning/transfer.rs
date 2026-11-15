//! Pushes the Ansible playbook bundle to the remote host over SFTP.

use std::collections::BTreeSet;

use crate::infra::error::{InfraError, Result};
use crate::infra::ssh::SshClient;
use crate::shared::shell::Script;

/// A single file to place on the remote host, relative to the bundle root.
pub struct RemoteFile {
    /// Path relative to the remote root (e.g. `"playbooks/provision.yml"`).
    pub relative_path: String,
    /// File contents (typically embedded via `include_bytes!`).
    pub contents: &'static [u8],
}

/// Uploads `files` under `remote_root`, creating parent directories first.
pub async fn upload_files(ssh: &SshClient, remote_root: &str, files: &[RemoteFile]) -> Result<()> {
    let dirs = parent_dirs(remote_root, files);
    if !dirs.is_empty() {
        let output = ssh.exec(&mkdir_script(&dirs)?).await?;
        if !output.success() {
            return Err(InfraError::Ssh(format!(
                "failed to create the bundle directories (exit {}): {}",
                output.exit_code,
                output.stderr.trim()
            )));
        }
    }

    for file in files {
        let path = format!("{remote_root}/{}", file.relative_path);
        ssh.upload(&path, file.contents).await?;
    }

    Ok(())
}

/// Sets the file `path` to mode 0600.
pub(crate) fn make_private(path: &str) -> Result<Script> {
    let mut script = Script::new();
    script.var("FILE", path)?;
    script.line("chmod 600 -- \"$FILE\"");
    Ok(script)
}

/// Removes the file `path`, if it exists.
pub(crate) fn remove_file(path: &str) -> Result<Script> {
    let mut script = Script::new();
    script.var("FILE", path)?;
    script.line("rm -f -- \"$FILE\"");
    Ok(script)
}

/// Creates every directory of `dirs`, given as the script's parameters.
fn mkdir_script(dirs: &[String]) -> Result<Script> {
    let mut script = Script::new();
    for dir in dirs {
        script.arg(dir)?;
    }
    script.line("mkdir -p -- \"$@\"");
    Ok(script)
}

/// Computes the sorted, de-duplicated set of parent directories that must exist
/// before the files can be uploaded.
fn parent_dirs(remote_root: &str, files: &[RemoteFile]) -> Vec<String> {
    let mut dirs = BTreeSet::new();
    for file in files {
        let full = format!("{remote_root}/{}", file.relative_path);
        if let Some(idx) = full.rfind('/') {
            dirs.insert(full[..idx].to_string());
        }
    }
    dirs.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> RemoteFile {
        RemoteFile {
            relative_path: path.to_string(),
            contents: b"",
        }
    }

    #[test]
    fn parent_dirs_are_unique_and_sorted() {
        let files = [
            file("playbooks/provision.yml"),
            file("playbooks/prepare-ssh.yml"),
            file("roles/podman/tasks/main.yml"),
        ];
        let dirs = parent_dirs("/opt/fadogen/ansible", &files);
        assert_eq!(
            dirs,
            vec![
                "/opt/fadogen/ansible/playbooks".to_string(),
                "/opt/fadogen/ansible/roles/podman/tasks".to_string(),
            ]
        );
    }

    #[test]
    fn parent_dirs_handles_root_level_files() {
        let files = [file("ansible.cfg")];
        let dirs = parent_dirs("/opt/fadogen/ansible", &files);
        assert_eq!(dirs, vec!["/opt/fadogen/ansible".to_string()]);
    }
}
