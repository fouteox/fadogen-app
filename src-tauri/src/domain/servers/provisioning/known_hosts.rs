//! Per-device trust-on-first-use (TOFU) pinning of server SSH host keys.
//!
//! Like `~/.ssh/known_hosts`, this is local to the device: the fingerprint a
//! given device saw on first contact is the one it verifies against later. It is
//! deliberately NOT stored on the shared (encrypted) `Server` aggregate, so every
//! member pins independently and no admin signing key is involved.

use std::path::Path;

use sqlx::SqlitePool;

use crate::infra::error::Result;
use crate::infra::ssh::{SshAuth, SshClient, SshConfig};

/// Returns the pinned host-key fingerprint for `server_id`, if first contact has
/// already happened on this device.
pub(crate) async fn pinned_fingerprint(
    pool: &SqlitePool,
    server_id: &str,
) -> Result<Option<String>> {
    let fingerprint =
        sqlx::query_scalar("SELECT fingerprint FROM ssh_known_hosts WHERE server_id = ?")
            .bind(server_id)
            .fetch_optional(pool)
            .await?;
    Ok(fingerprint)
}

/// Pins `fingerprint` for `server_id` on first contact. Idempotent: a later
/// connection never overwrites the originally trusted key.
async fn pin_fingerprint(pool: &SqlitePool, server_id: &str, fingerprint: &str) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO ssh_known_hosts (server_id, fingerprint, captured_at) VALUES (?, ?, ?)",
    )
    .bind(server_id)
    .bind(fingerprint)
    .bind(crate::infra::now_rfc3339())
    .execute(pool)
    .await?;
    Ok(())
}

/// Forgets the pinned host key for `server_id`, e.g. when the server is deleted,
/// so no orphan row is left behind.
pub async fn forget(pool: &SqlitePool, server_id: &str) -> Result<()> {
    sqlx::query("DELETE FROM ssh_known_hosts WHERE server_id = ?")
        .bind(server_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Pins the fingerprint captured by `ssh` for `server_id` when this was first
/// contact (nothing pinned yet).
async fn pin_if_first_contact(
    pool: &SqlitePool,
    server_id: &str,
    was_first_contact: bool,
    ssh: &SshClient,
) {
    if was_first_contact
        && let Some(fingerprint) = ssh.host_key_fingerprint()
        && let Err(e) = pin_fingerprint(pool, server_id, &fingerprint).await
    {
        // Pinning is local bookkeeping, not a security gate: a transient DB write
        // error must not drop a healthy connection or burn the connect deadline.
        log::warn!("[SSH] Failed to pin host key for server {server_id}: {e}");
    }
}

/// Opens a direct SSH connection with TOFU host-key verification keyed on
/// `server_id`: verifies against the pinned fingerprint if one exists, otherwise
/// accepts first contact and pins what it sees.
pub async fn connect_with_tofu(
    pool: &SqlitePool,
    server_id: &str,
    mut config: SshConfig,
) -> Result<SshClient> {
    let pinned = pinned_fingerprint(pool, server_id).await?;
    let was_first_contact = pinned.is_none();
    config.expected_host_key = pinned;

    let ssh = SshClient::connect(config).await?;
    pin_if_first_contact(pool, server_id, was_first_contact, &ssh).await;
    Ok(ssh)
}

/// Same as [`connect_with_tofu`] but over a proxy command (e.g. `cloudflared
/// access ssh`). The host key seen through the tunnel is still the target's, so
/// pinning carries over between direct and tunneled connections.
pub async fn connect_via_with_tofu(
    pool: &SqlitePool,
    server_id: &str,
    program: &Path,
    args: &[String],
    username: &str,
    auth: SshAuth,
) -> Result<SshClient> {
    let pinned = pinned_fingerprint(pool, server_id).await?;
    let was_first_contact = pinned.is_none();

    let ssh = SshClient::connect_via(program, args, username, auth, pinned).await?;
    pin_if_first_contact(pool, server_id, was_first_contact, &ssh).await;
    Ok(ssh)
}
