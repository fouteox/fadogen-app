//! Runs Ansible playbooks against an **already-provisioned** server.
//!
//! After the initial provisioning run, root and password auth are disabled and
//! (with a tunnel) the public SSH port is closed. The only remaining way in is
//! the key-only, passwordless-sudo `admin` user, reached directly by key, or
//! through the Cloudflare tunnel via the bundled `cloudflared` when the port is
//! shut. This module reconnects as `admin`, re-uploads the playbook bundle into
//! its home, ensures the Ansible runtime, and runs a playbook.
//!
//! It is the shared foundation for every post-provision operation
//! (re-provisioning, key rotations, future site deployment): each only differs
//! in the playbook and its variables.

use std::collections::BTreeMap;

use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;

use super::model::ProvisioningEvent;
use super::runner::{self, PlaybookRun};
use super::service::ADMIN_USER;
use super::{assets, bootstrap, known_hosts, shell_quote, transfer};
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::teams::model::Server;
use crate::infra::error::InfraError;
use crate::infra::ssh::{SshAuth, SshClient, SshConfig};

/// A sensitive value written to a 0600 file on the target, never passed on argv.
///
/// `var_name` is set, in the playbook's extra-vars, to the file's **absolute**
/// path on the target, modules like `docker_secret`'s `data_src` resolve paths
/// against their own temp working directory, so a relative path would not work.
pub struct SecretFile {
    /// Path relative to the private per-run bundle directory.
    pub relative_path: String,
    /// File contents.
    pub contents: String,
    /// Extra-var name to set to the file's absolute path on the target.
    pub var_name: String,
}

/// Connects to an already-provisioned `server` as the `admin` user, directly by
/// key, or through the Cloudflare tunnel (`cloudflared access ssh`) when the
/// public SSH port has been closed.
async fn connect_admin(pool: &SqlitePool, server: &Server) -> Result<SshClient> {
    let admin_private = server
        .admin_private_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no admin private key".to_string()))?;
    connect_as(pool, server, ADMIN_USER, admin_private).await
}

/// Connects to an already-provisioned `server` as `username` with `private_key`,
/// directly by key, or through the Cloudflare tunnel when the public SSH port has
/// been closed. Generalizes [`connect_admin`] to any provisioned identity; key
/// rotation uses it to verify a freshly deployed key authenticates as its user.
pub(crate) async fn connect_as(
    pool: &SqlitePool,
    server: &Server,
    username: &str,
    private_key: &str,
) -> Result<SshClient> {
    let auth = SshAuth::PrivateKey {
        pem: private_key.to_string(),
        passphrase: None,
    };

    match server.tunnel.as_ref().filter(|t| t.tunnel_id.is_some()) {
        Some(tunnel) => {
            let program = crate::infra::paths::cloudflared_binary_path()?;
            if !program.exists() {
                return Err(InfraError::Ssh(
                    "cloudflared binary not found; cannot reach the tunneled server".to_string(),
                )
                .into());
            }
            let args = [
                "access".to_string(),
                "ssh".to_string(),
                "--hostname".to_string(),
                tunnel.ssh_hostname(),
            ];
            known_hosts::connect_via_with_tofu(pool, &server.id, &program, &args, username, auth)
                .await
                .map_err(ServerError::from)
        }
        None => known_hosts::connect_with_tofu(
            pool,
            &server.id,
            SshConfig {
                host: server.ip.clone(),
                port: server.port.unwrap_or(22),
                username: username.to_string(),
                auth,
                expected_host_key: None,
            },
        )
        .await
        .map_err(ServerError::from),
    }
}

/// Resolves the connecting user's home directory, for building absolute paths to
/// uploaded secret files.
async fn resolve_home(ssh: &SshClient) -> Result<String> {
    let output = ssh.exec("echo \"$HOME\"").await?;
    let home = output.stdout.trim();
    if output.success() && !home.is_empty() {
        Ok(home.to_string())
    } else {
        Err(InfraError::Ssh("could not resolve the admin home directory".to_string()).into())
    }
}

/// Reconnects as `admin`, re-uploads the bundle, ensures the Ansible runtime +
/// roles, and runs `playbooks` in order (sharing `extra_vars` and any
/// `secret_files`) within the single admin session.
///
/// `admin` has passwordless sudo, so no become-password file is needed. Secret
/// files are written 0600 once, their absolute paths injected into the variables,
/// and removed once the run finishes (whatever its outcome). When re-provisioning
/// a tunneled server, the port-closing playbook must come **last**: the
/// already-established admin session survives it (ESTABLISHED,RELATED + loopback),
/// like the first provisioning run.
pub async fn run_playbooks_as_admin<F>(
    pool: &SqlitePool,
    server: &Server,
    playbooks: &[&str],
    extra_vars: &BTreeMap<String, String>,
    secret_files: &[SecretFile],
    cancel: &CancellationToken,
    on_event: &mut F,
) -> Result<()>
where
    F: FnMut(ProvisioningEvent),
{
    if cancel.is_cancelled() {
        return Err(InfraError::Ssh("provisioning cancelled".into()).into());
    }
    on_event(ProvisioningEvent::Progress(
        "Connecting to the server as admin…".into(),
    ));
    let ssh = connect_admin(pool, server).await?;
    let home = resolve_home(&ssh).await?;
    let id = uuid::Uuid::new_v4().to_string();
    let root = format!("{home}/.fadogen/runs/{id}");
    let unit = format!("fadogen-admin-{id}.service");
    let result = async {
        // Uploads never share a mutable tree. The private parent protects even
        // newly-created SFTP files before their final mode is applied.
        checked_exec(&ssh, &format!("umask 077; mkdir -p {}", shell_quote(&root))).await?;
        transfer::upload_files(&ssh, &root, &assets::bundle()).await?;
        let staged = stage_run(&root, &id, playbooks, extra_vars, secret_files)?;
        for (target, contents) in &staged.private_files {
            ssh.upload(target, contents).await?;
            checked_exec(&ssh, &format!("chmod 600 {}", shell_quote(target))).await?;
        }
        ssh.upload(&format!("{root}/run.sh"), staged.script.as_bytes()).await?;
        if cancel.is_cancelled() {
            return Err(InfraError::Ssh("provisioning cancelled".into()));
        }
        let command = service_command(&home, &root, &unit);
        let mut assembler = super::output::LineAssembler::new();
        let mut transcript = Vec::new();
        let code = {
        let stream = ssh.exec_streaming(&command, |chunk| {
            let bytes = match chunk {
                crate::infra::ssh::SshChunk::Stdout(bytes) | crate::infra::ssh::SshChunk::Stderr(bytes) => bytes,
            };
            assembler.push(&bytes, |line| {
                transcript.push(line.to_string());
                if let Some(label) = super::output::task_label(line) {
                    on_event(ProvisioningEvent::Progress(label));
                }
                on_event(ProvisioningEvent::Log(line.to_string()));
            });
        });
        tokio::pin!(stream);
        tokio::select! {
            result = &mut stream => result?,
            () = cancel.cancelled() => {
                // The marker prevents a not-yet-registered service from starting
                // mutations. Once registered, stop waits for the whole cgroup,
                // including sudo descendants, before releasing its inherited lock.
                let stop = cancel_command(&root, &unit);
                let _ = tokio::time::timeout(std::time::Duration::from_secs(45), ssh.exec(&stop)).await;
                let _ = tokio::time::timeout(std::time::Duration::from_secs(45), &mut stream).await;
                return Err(InfraError::Ssh("provisioning cancelled; remote service stop requested".into()));
            }
        }
        };
        if code != 0 {
            let lines: Vec<&str> = transcript.iter().map(String::as_str).collect();
            return Err(InfraError::Ssh(super::output::summarize_failures(&lines)
                .unwrap_or_else(|| format!("admin provisioning exited with code {code}"))));
        }
        Ok(())
    }.await;
    // ExecStopPost owns cleanup once a service has started. Only remove a
    // pre-service staging directory when systemd confirms the unit is absent;
    // an unknown SSH outcome must never race a still-running remote operation.
    let cleanup = format!(
        "state=$(sudo -n systemctl show {} -p LoadState --value) && [ \"$state\" = not-found ] && rm -rf -- {}",
        shell_quote(&unit),
        shell_quote(&root)
    );
    let _ = ssh.exec(&cleanup).await;
    let _ = ssh.disconnect().await;
    result.map_err(ServerError::from)
}

/// What a run writes under its private directory `root`: the files set to
/// 0600, the secret files then the extra-vars that name them, and the script
/// the service runs. Only secret files carry secret values; the extra-vars
/// and the script carry their absolute paths.
pub(super) struct StagedRun {
    pub private_files: Vec<(String, Vec<u8>)>,
    pub script: String,
}

pub(super) fn stage_run(
    root: &str,
    id: &str,
    playbooks: &[&str],
    extra_vars: &BTreeMap<String, String>,
    secret_files: &[SecretFile],
) -> crate::infra::error::Result<StagedRun> {
    let mut private_files = Vec::new();
    let mut vars = extra_vars.clone();
    for secret in secret_files {
        let path = std::path::Path::new(&secret.relative_path);
        if path
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err(InfraError::Ssh(
                "secret file must stay inside the run directory".into(),
            ));
        }
        let target = format!("{root}/{}", secret.relative_path);
        private_files.push((target.clone(), secret.contents.as_bytes().to_vec()));
        vars.insert(secret.var_name.clone(), target);
    }
    let vars_file = format!("{root}/.fadogen-vars.json");
    let json = serde_json::to_vec(&vars).map_err(|e| InfraError::Ssh(e.to_string()))?;
    private_files.push((vars_file.clone(), json));
    let mut commands = vec![
        bootstrap::bootstrap_script(None),
        bootstrap::roles_command(root),
    ];
    for playbook in playbooks {
        let run = PlaybookRun {
            remote_root: root,
            playbook,
            extra_vars: &vars,
            tags: &[],
            become_password_file: None,
        };
        commands.push(runner::build_command(&run, Some(&vars_file), id)?);
    }
    Ok(StagedRun {
        private_files,
        script: sequence_script(root, &commands),
    })
}

async fn checked_exec(ssh: &SshClient, command: &str) -> crate::infra::error::Result<()> {
    let output = ssh.exec(command).await?;
    if output.success() {
        Ok(())
    } else {
        Err(InfraError::Ssh(format!(
            "remote staging failed (exit {})",
            output.exit_code
        )))
    }
}

fn cancel_command(root: &str, unit: &str) -> String {
    format!(
        "touch {} && sudo -n systemctl stop {}",
        shell_quote(&format!("{root}/cancelled")),
        shell_quote(unit)
    )
}

fn sequence_script(root: &str, commands: &[String]) -> String {
    // flock's descriptor is inherited by the shell and all mutating descendants.
    // Failure in any step prevents later playbooks from running.
    let mut script = format!(
        "set -eu\numask 077\n[ ! -e {} ] || exit 125\n",
        shell_quote(&format!("{root}/cancelled"))
    );
    for command in commands {
        script.push_str("(\n");
        script.push_str(command);
        script.push_str("\n)\n");
    }
    script
}

fn systemd_word(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$")
    )
}

pub(super) fn service_command(home: &str, root: &str, unit: &str) -> String {
    let cleanup = format!("ExecStopPost=/bin/rm -rf -- {}", systemd_word(root));
    let args = [
        "sudo",
        "-n",
        "systemd-run",
        "--quiet",
        "--wait",
        "--pipe",
        "--collect",
        "--service-type=exec",
        "--expand-environment=no",
        "--uid=admin",
        "--property=KillMode=control-group",
        "--property=TimeoutStopSec=30s",
        "--property=UMask=0077",
    ];
    format!(
        "{} {} {} {} {} {} /usr/bin/flock -w 60 {} /bin/sh {}",
        args.join(" "),
        shell_quote(&format!("--unit={unit}")),
        shell_quote(&format!("--setenv=HOME={home}")),
        "--setenv=USER=admin --setenv=LOGNAME=admin",
        shell_quote(&format!("--working-directory={root}")),
        shell_quote(&format!("--property={cleanup}")),
        shell_quote(&format!("{home}/.fadogen/admin-provisioning.lock")),
        shell_quote(&format!("{root}/run.sh"))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_stops_before_later_mutations_after_failure_or_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let marker = dir.path().join("mutated");
        let mutate = format!("touch {}", shell_quote(marker.to_str().unwrap()));
        let run = |commands: &[String]| {
            std::process::Command::new("sh")
                .arg("-c")
                .arg(sequence_script(root, commands))
                .status()
                .unwrap()
        };
        assert!(!run(&["false".into(), mutate.clone()]).success());
        assert!(!marker.exists());
        std::fs::write(dir.path().join("cancelled"), "").unwrap();
        assert!(!run(std::slice::from_ref(&mutate)).success());
        assert!(!marker.exists());
        std::fs::remove_file(dir.path().join("cancelled")).unwrap();
        assert!(run(&[mutate]).success());
        assert!(marker.exists());
    }

    #[cfg(unix)]
    #[test]
    fn cancellation_marks_staging_even_when_unit_is_not_registered_yet() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let sudo = dir.path().join("sudo");
        std::fs::write(&sudo, "#!/bin/sh\nexit 5\n").unwrap();
        std::fs::set_permissions(&sudo, std::fs::Permissions::from_mode(0o700)).unwrap();
        let status = std::process::Command::new("sh")
            .arg("-c")
            .arg(cancel_command(root, "fadogen-admin-id.service"))
            .env("PATH", format!("{root}:/usr/bin:/bin"))
            .status()
            .unwrap();
        assert!(!status.success());
        assert!(dir.path().join("cancelled").exists());
        let status = std::process::Command::new("sh")
            .arg("-c")
            .arg(sequence_script(root, &["exit 0".into()]))
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(125));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn remote_flock_survives_parent_exit_until_mutating_descendants_finish() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("lock");
        let release = dir.path().join("release");
        let waiter = format!(
            "while [ ! -e {} ]; do sleep 0.01; done",
            shell_quote(release.to_str().unwrap())
        );
        let child = format!("timeout 10 sh -c {} &", shell_quote(&waiter));
        assert!(
            std::process::Command::new("flock")
                .arg(&lock)
                .args(["sh", "-c", &child])
                .status()
                .unwrap()
                .success()
        );
        assert!(
            !std::process::Command::new("flock")
                .args(["-w", "0.05"])
                .arg(&lock)
                .arg("true")
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(&release, "").unwrap();
        assert!(
            std::process::Command::new("flock")
                .args(["-w", "5"])
                .arg(&lock)
                .arg("true")
                .status()
                .unwrap()
                .success()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cancellation_while_waiting_for_remote_lock_prevents_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let lock = dir.path().join("lock");
        let acquired = dir.path().join("acquired");
        let release = dir.path().join("release");
        let waiter = format!(
            "while [ ! -e {} ]; do sleep 0.01; done",
            shell_quote(release.to_str().unwrap())
        );
        let mut holder = std::process::Command::new("flock")
            .arg(&lock)
            .args([
                "sh",
                "-c",
                &format!(
                    "touch {}; timeout 10 sh -c {}",
                    shell_quote(acquired.to_str().unwrap()),
                    shell_quote(&waiter)
                ),
            ])
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !acquired.exists() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let marker = dir.path().join("mutated");
        let script = sequence_script(
            root,
            &[format!("touch {}", shell_quote(marker.to_str().unwrap()))],
        );
        let mut waiting = std::process::Command::new("flock")
            .args(["-w", "5"])
            .arg(&lock)
            .args(["sh", "-c", &script])
            .spawn()
            .unwrap();
        std::fs::write(dir.path().join("cancelled"), "").unwrap();
        std::fs::write(&release, "").unwrap();
        assert_eq!(waiting.wait().unwrap().code(), Some(125));
        assert!(holder.wait().unwrap().success());
        assert!(!marker.exists());
    }

    #[test]
    fn service_holds_one_bounded_lock_for_the_entire_admin_cgroup() {
        let command = service_command(
            "/home/admin",
            "/home/admin/.fadogen/runs/id",
            "fadogen-admin-id.service",
        );
        assert!(command.contains("--wait --pipe --collect"));
        assert!(command.contains("--uid=admin"));
        assert!(command.contains("KillMode=control-group"));
        assert!(command.contains("ExecStopPost=/bin/rm -rf --"));
        assert!(command.contains(
            "/usr/bin/flock -w 60 '/home/admin/.fadogen/admin-provisioning.lock' /bin/sh"
        ));
        assert!(!command.contains("--close"));
    }
}
