//! Removes the app's keys from a host whose provisioning has not completed.
//!
//! Such a host has no site and no deployment lock, and its keys are removed
//! rather than replaced: the initial credentials, or the `admin` identity,
//! still open it.

use sqlx::SqlitePool;

use super::bootstrap_rotation::{key_blob, root_username};
use super::model::ProvisioningEvent;
use super::post_provision::connect_admin;
use super::service::{ADMIN_USER, MANAGED_USER, connect_initial, public_keys};
use crate::domain::servers::error::Result;
use crate::domain::teams::model::Server;
use crate::infra::error::InfraError;
use crate::infra::ssh::{SshClient, public_key_from_private};
use crate::shared::shell::Script;

/// Removes the managed and admin keys of `server` from its host, over the
/// initial credentials, which open it until it is hardened. A host the keys
/// never reached is left as it is.
pub(crate) async fn retire_deployed_keys<F>(
    pool: &SqlitePool,
    server: &Server,
    on_event: &mut F,
) -> Result<()>
where
    F: FnMut(ProvisioningEvent),
{
    let (managed_public, admin_public) = public_keys(server)?;
    let script = removal_script(
        server.sudo_password.as_deref(),
        &[key_blob(managed_public)?, key_blob(admin_public)?],
        &[MANAGED_USER, ADMIN_USER],
    )?;
    on_event(ProvisioningEvent::Progress(
        "Purging the old SSH keys…".to_string(),
    ));
    run(connect_initial(pool, server).await?, &script).await
}

/// Removes the bootstrap key of `server`, and the one an interrupted rotation
/// still owes a purge, from the root account, as `admin`.
pub(crate) async fn revoke_bootstrap_key<F>(
    pool: &SqlitePool,
    server: &Server,
    on_event: &mut F,
) -> Result<()>
where
    F: FnMut(ProvisioningEvent),
{
    let mut blobs = Vec::new();
    if let Some(private) = &server.initial_private_key {
        blobs.push(key_blob(&public_key_from_private(private)?)?);
    }
    if let Some(public) = &server.previous_initial_public {
        blobs.push(key_blob(public)?);
    }
    let script = removal_script(None, &blobs, &[&root_username(server)])?;
    on_event(ProvisioningEvent::Progress(
        "Purging the old root SSH key…".to_string(),
    ));
    run(connect_admin(pool, server).await?, &script).await
}

async fn run(ssh: SshClient, script: &Script) -> Result<()> {
    let output = ssh.exec(script).await;
    let _ = ssh.disconnect().await;
    let output = output?;
    if output.success() {
        return Ok(());
    }
    Err(InfraError::Ssh(format!(
        "failed to remove the old SSH keys (exit {}): {}",
        output.exit_code,
        output.stderr.trim()
    ))
    .into())
}

/// Removes every `authorized_keys` line of the account running it one of whose
/// fields is a key of `BLOBS`, whatever options or comment surround it. awk
/// reads the keys from its environment, where no escape sequence is interpreted.
const REMOVE: &str = r#"set -eu
keys="$HOME/.ssh/authorized_keys"
[ -f "$keys" ] || exit 0
umask 077
awk 'BEGIN { split(ENVIRON["BLOBS"], list, " "); for (i in list) removed[list[i]] }
{ for (i = 1; i <= NF; i++) if ($i in removed) next } 1' "$keys" > "$keys.tmp"
mv -f -- "$keys.tmp" "$keys""#;

/// As root, runs `REMOVE` as each account named after the first two
/// parameters, so that root never writes in a directory an account controls.
/// An account the host lacks holds no key.
const FOR_EACH_ACCOUNT: &str = r#"set -eu
blobs=$1 remove=$2
shift 2
for account do
  entry=$(getent passwd "$account") || continue
  home=$(printf '%s\n' "$entry" | cut -d: -f6)
  runuser -u "$account" -- env "HOME=$home" "BLOBS=$blobs" sh -c "$remove"
done"#;

/// Reaches root the way the connecting account can. The sudo password travels
/// through a pipe from the shell's own `printf`, never on an argv.
const AS_ROOT: &str = r#"set -eu
if [ "$(id -u)" = 0 ]; then
  sh -c "$FOR_EACH_ACCOUNT" sh "$BLOBS" "$REMOVE" "$@" < /dev/null
elif [ -n "$SUDO_PASSWORD" ]; then
  printf '%s\n' "$SUDO_PASSWORD" |
    sudo -S -k -p '' sh -c "$FOR_EACH_ACCOUNT" sh "$BLOBS" "$REMOVE" "$@"
else
  sudo -n sh -c "$FOR_EACH_ACCOUNT" sh "$BLOBS" "$REMOVE" "$@" < /dev/null
fi"#;

/// Builds the script that removes the keys whose blobs are `blobs` from each of
/// `accounts`.
fn removal_script(
    sudo_password: Option<&str>,
    blobs: &[String],
    accounts: &[&str],
) -> Result<Script> {
    let mut script = Script::new();
    script
        .var("SUDO_PASSWORD", sudo_password.unwrap_or(""))?
        .var("BLOBS", blobs.join(" "))?
        .var("REMOVE", REMOVE)?
        .var("FOR_EACH_ACCOUNT", FOR_EACH_ACCOUNT)?;
    for account in accounts {
        script.arg(account)?;
    }
    script.line(AS_ROOT);
    Ok(script)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::infra::ssh::run_like_a_server;
    use crate::shared::test_exec::write_executable;
    use std::path::Path;

    const KEPT: &str = "ssh-ed25519 SITE site";

    /// A host with the accounts `deploy` and `admin`, no `ghost`, and a sudo that
    /// asks for the password `hunter2` when `sudo_asks`.
    fn host(uid: u32, sudo_asks: bool) -> tempfile::TempDir {
        let host = tempfile::tempdir().unwrap();
        let bin = host.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let sudo = if sudo_asks {
            r#"[ "$1" = -S ] || exit 1
read -r password; [ "$password" = hunter2 ] || exit 1; shift 4; exec "$@""#
        } else {
            r#"[ "$1" = -n ] || exit 1; shift; exec "$@""#
        };
        for (name, body) in [
            ("id", format!("echo {uid}")),
            ("sudo", sudo.to_string()),
            (
                "getent",
                r#"[ -d "$HOMES/$2" ] && echo "$2:x:1:1::$HOMES/$2:/bin/sh""#.to_string(),
            ),
            (
                "runuser",
                r#"echo "$2" >> "$HOMES/ran-as"; shift 3; exec "$@""#.to_string(),
            ),
        ] {
            write_executable(&bin.join(name), &format!("#!/bin/sh\n{body}\n"), 0o755);
        }
        for account in ["deploy", "admin"] {
            let ssh = host.path().join(account).join(".ssh");
            std::fs::create_dir_all(&ssh).unwrap();
            std::fs::write(
                ssh.join("authorized_keys"),
                format!(
                    "ssh-ed25519 MANAGED\n{KEPT}\nrestrict ssh-ed25519 ADMIN old@fadogen\n\
                     ssh-ed25519 MANAGEDLONGER\n"
                ),
            )
            .unwrap();
        }
        host
    }

    fn removed(host: &Path, sudo_password: Option<&str>) -> bool {
        let script = removal_script(
            sudo_password,
            &["MANAGED".into(), "ADMIN".into()],
            &["deploy", "ghost", "admin"],
        )
        .unwrap();
        let path = std::env::join_paths(std::iter::once(host.join("bin")).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        run_like_a_server(&script, b"", |command| {
            command.env("PATH", path).env("HOMES", host);
        })
        .status
        .success()
    }

    #[test]
    fn the_keys_leave_every_account_and_nothing_else_does() {
        for (path_to_root, uid, sudo_asks, password) in [
            ("none needed", 0, false, None),
            ("open sudo", 1000, false, None),
            ("sudo that asks", 1000, true, Some("hunter2")),
        ] {
            let host = host(uid, sudo_asks);
            // Twice: a retry after a lost connection finds nothing left to remove.
            for _ in 0..2 {
                assert!(removed(host.path(), password), "{path_to_root}");
            }
            for account in ["deploy", "admin"] {
                assert_eq!(
                    std::fs::read_to_string(host.path().join(account).join(".ssh/authorized_keys"))
                        .unwrap(),
                    format!("{KEPT}\nssh-ed25519 MANAGEDLONGER\n")
                );
            }
            assert_eq!(
                std::fs::read_to_string(host.path().join("ran-as")).unwrap(),
                "deploy\nadmin\ndeploy\nadmin\n",
                "each file is written by the account that owns it"
            );
        }
    }

    #[test]
    fn a_refused_sudo_password_is_a_failure() {
        let host = host(1000, true);
        assert!(!removed(host.path(), Some("wrong")));
    }
}
