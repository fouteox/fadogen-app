//! Bootstrap (root) SSH-key rotation for an UNPROVISIONED cloud server after a
//! member removal, credential-rotation Phase D.
//!
//! A removed member decrypted the server's `initial_private_key`: the bootstrap
//! key whose public half the provider injected into the VPS's root account. On a
//! cloud server that was created but never finished provisioning, the host is not
//! hardened yet, root login is on and port 22 is open, so that key is live root
//! access. Phase B only regenerated the (undeployed) managed/admin keypairs of
//! such a server in-blob; the bootstrap key, already authorized on the host, can
//! only be revoked by rewriting root's `authorized_keys`. This module is that
//! rotation.
//!
//! **The connection path differs from Phase B/C.** There is no `admin` user or
//! tunnel yet, so we connect as **root directly on port 22** with the OLD
//! bootstrap key, the very credential `provision()` uses for its first
//! connection. The anti-lockout order mirrors [`super::key_rotation`]: deploy the
//! new root key *alongside* the old one → verify it authenticates → (the caller
//! persists it into the blob) → purge the old key. Persisting between the two
//! steps is what makes a crash safe: the host only ever drops the old root key
//! once the blob already holds a working new one, so `provision()` and the purge
//! always have a connectable bootstrap key.
//!
//! The purge removes the old key by its **key blob** (the base64 field), not an
//! exact line match: the provider injected that line, so its comment/format may
//! differ from ours. Matching the blob is robust to that while still removing only
//! the named old key (never a concurrent peer's freshly added one), preserving the
//! cross-device safety of Phase B's named purge.

use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;

use super::known_hosts;
use super::model::ProvisioningEvent;
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::teams::model::Server;
use crate::infra::error::InfraError;
use crate::infra::ssh::{
    SshAuth, SshClient, SshConfig, generate_ed25519_keypair, public_key_from_private,
};
use crate::shared::shell::shell_quote;

/// A freshly generated bootstrap keypair the caller persists into the blob once
/// the new root key is deployed and verified (before the old one is purged).
pub struct RotatedBootstrap {
    pub private_openssh: String,
    pub public_openssh: String,
}

/// Step 1, mints a fresh bootstrap keypair, appends its public half to root's
/// `authorized_keys` (connecting as root with the server's current/OLD bootstrap
/// key, our only access), and **verifies** the new key authenticates as root via
/// a fresh reconnect.
///
/// The deploy is additive, so the old key keeps working throughout, a failed
/// verification aborts before anything is removed, leaving the server reachable.
/// Returns the new keypair for the caller to persist into the blob *before*
/// calling [`purge_old_bootstrap_key`].
pub async fn deploy_new_bootstrap_key<F>(
    pool: &SqlitePool,
    server: &Server,
    cancel: &CancellationToken,
    on_event: &mut F,
) -> Result<RotatedBootstrap>
where
    F: FnMut(ProvisioningEvent),
{
    let old_private = server
        .initial_private_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no bootstrap key to rotate".into()))?;
    let username = root_username(server);
    let new = generate_ed25519_keypair()?;

    on_event(ProvisioningEvent::Progress(
        "Deploying the new root SSH key…".to_string(),
    ));
    let ssh = connect_root(pool, server, old_private).await?;
    let deployed = ssh.exec(&deploy_root_key_cmd(&new.public_openssh)).await;
    let _ = ssh.disconnect().await;
    let deployed = deployed?;
    if !deployed.success() {
        return Err(InfraError::Ssh(format!(
            "failed to deploy the new root key (exit {}): {}",
            deployed.exit_code,
            deployed.stderr.trim()
        ))
        .into());
    }

    if cancel.is_cancelled() {
        return Err(InfraError::Ssh("bootstrap rotation cancelled".to_string()).into());
    }

    on_event(ProvisioningEvent::Progress(
        "Verifying the new root SSH key…".to_string(),
    ));
    verify_root_key(pool, server, &username, &new.private_openssh).await?;

    Ok(RotatedBootstrap {
        private_openssh: new.private_openssh,
        public_openssh: new.public_openssh,
    })
}

/// Step 3, removes the OLD bootstrap public key from root's `authorized_keys`
/// (connecting as root with the now-persisted NEW key), keeping the new key.
///
/// `server` must already carry the rotated `initial_private_key` (the verified new
/// key): the connection authenticates with it, and the established root session
/// survives the change to its own `authorized_keys`. The old key is matched by its
/// **key blob** so a provider-reformatted line is still removed, and only that key
/// is removed (never a concurrent peer's new key), the cross-device safety of
/// Phase B's named purge.
pub async fn purge_old_bootstrap_key<F>(
    pool: &SqlitePool,
    server: &Server,
    old_public: &str,
    cancel: &CancellationToken,
    on_event: &mut F,
) -> Result<()>
where
    F: FnMut(ProvisioningEvent),
{
    if cancel.is_cancelled() {
        return Err(InfraError::Ssh("bootstrap rotation cancelled".to_string()).into());
    }

    let new_private = server
        .initial_private_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no bootstrap key".into()))?;
    let new_public = public_key_from_private(new_private)?;
    let old_blob = key_blob(old_public)?;

    on_event(ProvisioningEvent::Progress(
        "Purging the old root SSH key…".to_string(),
    ));
    let ssh = connect_root(pool, server, new_private).await?;
    let purged = ssh.exec(&purge_root_key_cmd(&old_blob, &new_public)).await;
    let _ = ssh.disconnect().await;
    let purged = purged?;
    if !purged.success() {
        return Err(InfraError::Ssh(format!(
            "failed to purge the old root key (exit {}): {}",
            purged.exit_code,
            purged.stderr.trim()
        ))
        .into());
    }
    Ok(())
}

/// The username to connect as for the bootstrap rotation: the server's initial
/// username (always `root` for a cloud server, where the bootstrap key lives).
fn root_username(server: &Server) -> String {
    server
        .username
        .clone()
        .unwrap_or_else(|| "root".to_string())
}

/// Opens a **direct** SSH connection as the root user with `private_key`. An
/// unprovisioned cloud server isn't hardened yet, so port 22 is open and root
/// login is on, there is no `admin`/tunnel path to use here.
async fn connect_root(pool: &SqlitePool, server: &Server, private_key: &str) -> Result<SshClient> {
    let config = SshConfig {
        host: server.ip.clone(),
        port: server.port.unwrap_or(22),
        username: root_username(server),
        auth: SshAuth::PrivateKey {
            pem: private_key.to_string(),
            passphrase: None,
        },
        expected_host_key: None,
    };
    known_hosts::connect_with_tofu(pool, &server.id, config)
        .await
        .map_err(ServerError::from)
}

/// Opens a fresh root connection with `private_key` and confirms it lands on the
/// root user, proving the freshly deployed key authenticates before the old one
/// is purged.
async fn verify_root_key(
    pool: &SqlitePool,
    server: &Server,
    username: &str,
    private_key: &str,
) -> Result<()> {
    let ssh = connect_root(pool, server, private_key).await?;
    let output = ssh.exec("id -un").await;
    let _ = ssh.disconnect().await;
    let output = output?;

    if output.success() && output.stdout.trim() == username {
        Ok(())
    } else {
        Err(InfraError::Ssh(format!(
            "rotated root key did not authenticate (got '{}')",
            output.stdout.trim()
        ))
        .into())
    }
}

/// Extracts an OpenSSH public key's blob (the base64 field, e.g. `AAAA…`), the
/// part that authenticates regardless of any trailing comment.
fn key_blob(public_openssh: &str) -> Result<String> {
    public_openssh
        .split_whitespace()
        .nth(1)
        .map(str::to_string)
        .ok_or_else(|| ServerError::Validation("malformed public key (no key blob)".into()))
}

/// Builds the idempotent shell that appends `new_public` to root's
/// `authorized_keys` (under `$HOME`, the root user's home) if its line is not
/// already present, creating the `.ssh` directory and file with the right modes.
fn deploy_root_key_cmd(new_public: &str) -> String {
    let key = shell_quote(new_public);
    format!(
        "set -eu; ak=\"$HOME/.ssh/authorized_keys\"; \
         mkdir -p \"$HOME/.ssh\"; chmod 700 \"$HOME/.ssh\"; \
         touch \"$ak\"; chmod 600 \"$ak\"; \
         grep -qxF {key} \"$ak\" || printf '%s\\n' {key} >> \"$ak\""
    )
}

/// Builds the shell that removes every `authorized_keys` line whose key blob
/// equals `old_blob` (robust to a provider-added comment or an options prefix),
/// then asserts the new key is still present so a botched edit fails loudly rather
/// than silently locking the server out.
fn purge_root_key_cmd(old_blob: &str, new_public: &str) -> String {
    let assign = shell_quote(&format!("b={old_blob}"));
    let newkey = shell_quote(new_public);
    format!(
        "set -eu; ak=\"$HOME/.ssh/authorized_keys\"; [ -f \"$ak\" ] || exit 1; \
         awk -v {assign} '{{for (i = 1; i <= NF; i++) if ($i == b) next}} 1' \"$ak\" > \"$ak.tmp\"; \
         mv \"$ak.tmp\" \"$ak\"; chmod 600 \"$ak\"; \
         grep -qxF {newkey} \"$ak\""
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_blob_extracts_the_base64_field() {
        assert_eq!(key_blob("ssh-ed25519 AAAABBBB").unwrap(), "AAAABBBB");
        // A trailing comment is ignored, the blob is the authenticating part.
        assert_eq!(
            key_blob("ssh-ed25519 AAAABBBB user@host").unwrap(),
            "AAAABBBB"
        );
        assert!(key_blob("ssh-ed25519").is_err());
    }

    #[test]
    fn deploy_root_key_cmd_appends_only_when_absent_and_quotes_the_key() {
        let cmd = deploy_root_key_cmd("ssh-ed25519 AAAA");
        // Idempotent: only appends if the exact line is absent.
        assert!(cmd.contains("grep -qxF 'ssh-ed25519 AAAA'"));
        assert!(cmd.contains(">> \"$ak\""));
        // Targets root's own authorized_keys via $HOME (we connect as root).
        assert!(cmd.contains("$HOME/.ssh/authorized_keys"));
        // Pure key management, never touches the firewall or hardening.
        for forbidden in [
            "firewall",
            "iptables",
            "provision-server",
            "PermitRootLogin",
        ] {
            assert!(!cmd.contains(forbidden), "{forbidden} must not appear");
        }
    }

    #[test]
    fn purge_root_key_cmd_removes_old_blob_and_asserts_the_new_key_survives() {
        let cmd = purge_root_key_cmd("OLDBLOB", "ssh-ed25519 NEWBLOB n@h");
        // Removes lines whose key blob matches the OLD key, by field, robust to a
        // provider-added comment or options prefix.
        assert!(cmd.contains("'b=OLDBLOB'"));
        assert!(cmd.contains("if ($i == b) next"));
        // Anti-lockout safety: the new key must still be present after the rewrite,
        // or the command fails (never silently empties authorized_keys).
        assert!(cmd.contains("grep -qxF 'ssh-ed25519 NEWBLOB n@h'"));
        // Pure key management, never touches the firewall or hardening.
        for forbidden in [
            "firewall",
            "iptables",
            "provision-server",
            "PermitRootLogin",
        ] {
            assert!(!cmd.contains(forbidden), "{forbidden} must not appear");
        }
    }
}
