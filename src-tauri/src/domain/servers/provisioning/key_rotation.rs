//! Automated SSH-key rotation for a provisioned server after a member removal.
//!
//! A removed member already decrypted the server's `admin` + `deploy` private
//! keys, so the only way to cut off their future SSH access is to deploy fresh
//! keypairs and purge the old ones from `authorized_keys`. This is the SSH core
//! of credential-rotation Phase B; the command layer wraps it in a resumable,
//! per-server background task that records the state in the team blob.
//!
//! Rotation is split into two steps with a blob write in between, driven by the
//! command layer:
//! 1. [`deploy_new_keys`], mint fresh keypairs, deploy them *alongside* the old
//!    ones (connecting with the OLD admin key), and verify they authenticate.
//! 2. the command persists the verified new keys into the blob.
//! 3. [`purge_old_keys`], rewrite `authorized_keys` exclusively to the new keys
//!    (connecting with the now-persisted NEW admin key).
//!
//! Persisting the new keys *between* the two steps is what makes a crash safe:
//! the old key is only ever removed from the server once the blob already holds a
//! working new key, so a device that dies mid-rotation is never locked out, the
//! resume picks the server back up with a key that still authenticates.

use std::collections::BTreeMap;

use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;

use super::model::ProvisioningEvent;
use super::post_provision;
use super::service::{ADMIN_USER, MANAGED_USER};
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::teams::model::Server;
use crate::infra::error::InfraError;
use crate::infra::ssh::generate_ed25519_keypair;
use crate::shared::shell::Script;

const ROTATE_KEYS_PLAYBOOK: &str = "playbooks/rotate-keys.yml";

/// The freshly generated keypairs an admin persists into the blob once a
/// server's new keys have been deployed and verified (before the old ones are
/// purged).
pub struct RotatedKeys {
    pub managed_private_key: String,
    pub managed_public_key: String,
    pub admin_private_key: String,
    pub admin_public_key: String,
}

/// Step 1, mints fresh `deploy` + `admin` keypairs, deploys them **alongside**
/// the old ones (connecting with the server's current/OLD admin key, our only
/// access), and **verifies** both new keys authenticate via a fresh reconnect
/// (direct or through the tunnel).
///
/// The deploy is additive, so the old key keeps working throughout, a failed
/// verification (the admin key is our re-entry path) aborts before anything is
/// removed, leaving the server reachable. Returns the new keypairs for the caller
/// to persist into the blob *before* calling [`purge_old_keys`].
pub async fn deploy_new_keys<F>(
    pool: &SqlitePool,
    server: &Server,
    cancel: &CancellationToken,
    on_event: &mut F,
) -> Result<RotatedKeys>
where
    F: FnMut(ProvisioningEvent),
{
    if server.managed_username.is_none() {
        return Err(ServerError::Validation(
            "server is not provisioned; nothing to rotate".to_string(),
        ));
    }

    let new_managed = generate_ed25519_keypair()?;
    let new_admin = generate_ed25519_keypair()?;

    on_event(ProvisioningEvent::Progress(
        "Deploying the new SSH keys…".to_string(),
    ));
    let deploy_vars = rotate_vars(
        &new_managed.public_openssh,
        &new_admin.public_openssh,
        false,
        None,
    );
    post_provision::run_playbooks_as_admin(
        pool,
        server,
        &[ROTATE_KEYS_PLAYBOOK],
        &deploy_vars,
        &[],
        cancel,
        on_event,
    )
    .await?;

    on_event(ProvisioningEvent::Progress(
        "Verifying the new SSH keys…".to_string(),
    ));
    verify_key(pool, server, ADMIN_USER, &new_admin.private_openssh).await?;
    verify_key(pool, server, MANAGED_USER, &new_managed.private_openssh).await?;

    Ok(RotatedKeys {
        managed_private_key: new_managed.private_openssh,
        managed_public_key: new_managed.public_openssh,
        admin_private_key: new_admin.private_openssh,
        admin_public_key: new_admin.public_openssh,
    })
}

/// Step 3, removes the SPECIFIC old keys (`old_managed_public` /
/// `old_admin_public`) from `authorized_keys`, after re-ensuring `server`'s (now
/// NEW, already-persisted) public keys are present.
///
/// `server` must carry the rotated keypairs: the connection authenticates with
/// `server.admin_private_key` (the verified new key) and the playbook keeps
/// `server.{managed,admin}_public_key`. The established admin session survives the
/// change to its own `authorized_keys`.
///
/// Removing only the named old keys (rather than rewriting the file wholesale) is
/// what keeps concurrent rotations by two admins safe: each leaves the other's
/// freshly-added new key in place, so the key the blob converges on always stays
/// authorized, no device is ever locked out.
pub async fn purge_old_keys<F>(
    pool: &SqlitePool,
    server: &Server,
    old_managed_public: &str,
    old_admin_public: &str,
    cancel: &CancellationToken,
    on_event: &mut F,
) -> Result<()>
where
    F: FnMut(ProvisioningEvent),
{
    let managed_public = server
        .managed_public_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no managed public key".to_string()))?;
    let admin_public = server
        .admin_public_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("server has no admin public key".to_string()))?;

    on_event(ProvisioningEvent::Progress(
        "Purging the old SSH keys…".to_string(),
    ));
    let purge_vars = rotate_vars(
        managed_public,
        admin_public,
        true,
        Some((old_managed_public, old_admin_public)),
    );
    post_provision::run_playbooks_as_admin(
        pool,
        server,
        &[ROTATE_KEYS_PLAYBOOK],
        &purge_vars,
        &[],
        cancel,
        on_event,
    )
    .await
}

/// Builds the extra-vars for `rotate-keys.yml`. The user names are the fixed
/// `deploy` / `admin` accounts; `purge` selects the deploy vs. purge phase; `old`
/// carries the specific `(managed, admin)` public keys to remove during a purge.
fn rotate_vars(
    managed_public: &str,
    admin_public: &str,
    purge: bool,
    old: Option<(&str, &str)>,
) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::new();
    vars.insert("fadogen_target_user".to_string(), MANAGED_USER.to_string());
    vars.insert(
        "fadogen_ssh_public_key".to_string(),
        managed_public.to_string(),
    );
    vars.insert("fadogen_admin_user".to_string(), ADMIN_USER.to_string());
    vars.insert(
        "fadogen_admin_public_key".to_string(),
        admin_public.to_string(),
    );
    vars.insert("rotate_purge".to_string(), purge.to_string());
    if let Some((old_managed, old_admin)) = old {
        vars.insert(
            "fadogen_old_ssh_public_key".to_string(),
            old_managed.to_string(),
        );
        vars.insert(
            "fadogen_old_admin_public_key".to_string(),
            old_admin.to_string(),
        );
    }
    vars
}

/// Opens a fresh connection as `username` with `private_key` (direct or via the
/// tunnel) and confirms it lands on that user, proving the freshly deployed key
/// authenticates before the old one is purged.
async fn verify_key(
    pool: &SqlitePool,
    server: &Server,
    username: &str,
    private_key: &str,
) -> Result<()> {
    let ssh = post_provision::connect_as(pool, server, username, private_key).await?;
    let output = ssh.exec(&Script::from_code("id -un")).await;
    let _ = ssh.disconnect().await;
    let output = output?;

    if output.success() && output.stdout.trim() == username {
        Ok(())
    } else {
        Err(InfraError::Ssh(format!(
            "rotated key for '{username}' did not authenticate (got '{}')",
            output.stdout.trim()
        ))
        .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotate_vars_deploy_phase_sets_new_keys_and_omits_old() {
        let vars = rotate_vars("MANAGED_PUB", "ADMIN_PUB", false, None);
        assert_eq!(vars.get("fadogen_target_user").unwrap(), MANAGED_USER);
        assert_eq!(vars.get("fadogen_admin_user").unwrap(), ADMIN_USER);
        assert_eq!(vars.get("fadogen_ssh_public_key").unwrap(), "MANAGED_PUB");
        assert_eq!(vars.get("fadogen_admin_public_key").unwrap(), "ADMIN_PUB");
        assert_eq!(vars.get("rotate_purge").unwrap(), "false");
        // The deploy phase never names old keys to remove.
        assert!(!vars.contains_key("fadogen_old_ssh_public_key"));
        assert!(!vars.contains_key("fadogen_old_admin_public_key"));
    }

    #[test]
    fn rotate_vars_purge_phase_names_the_specific_old_keys_to_remove() {
        let vars = rotate_vars("NEW_M", "NEW_A", true, Some(("OLD_M", "OLD_A")));
        assert_eq!(vars.get("rotate_purge").unwrap(), "true");
        // New keys are kept; the SPECIFIC old keys are named for removal (not a
        // wholesale rewrite), so a concurrent peer's new key is never collateral.
        assert_eq!(vars.get("fadogen_ssh_public_key").unwrap(), "NEW_M");
        assert_eq!(vars.get("fadogen_admin_public_key").unwrap(), "NEW_A");
        assert_eq!(vars.get("fadogen_old_ssh_public_key").unwrap(), "OLD_M");
        assert_eq!(vars.get("fadogen_old_admin_public_key").unwrap(), "OLD_A");
    }
}
