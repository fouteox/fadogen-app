//! Per-team lease between site-secret publication and the changes that revoke trust.
//!
//! A publication checks trust, then spends up to minutes creating the Podman secret
//! over SSH. An incident declaration or a member removal completing in between would
//! leave that object created after this device knew the secret was no longer
//! trusted. Publications therefore share the lease from their trust check to the end
//! of the remote call, and trust-revoking changes hold it exclusively: they wait for
//! the publications in flight, and publications starting meanwhile queue behind
//! them, Tokio's lock being write-preferring, then re-read a state that carries the
//! change.
//!
//! The lease is taken before the team blob lock, never while holding it. It only
//! orders the changes made on this device, which other devices learn through sync. A
//! removal or an incident received from a peer applies without waiting for it:
//! waiting would not stop a publication that already passed its check, and issuance
//! and the other team changes, which do not take the lease, would meanwhile keep
//! running on the old trust state for as long as the remote call lasts.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

type Registry = parking_lot::Mutex<HashMap<String, Arc<RwLock<()>>>>;

static LEASES: OnceLock<Registry> = OnceLock::new();

fn team_lease(team_id: &str) -> Arc<RwLock<()>> {
    LEASES
        .get_or_init(|| parking_lot::Mutex::new(HashMap::new()))
        .lock()
        .entry(team_id.to_string())
        .or_default()
        .clone()
}

/// Held by a publication until its remote call ends.
pub struct PublicationLease {
    _guard: OwnedRwLockReadGuard<()>,
}

pub(super) async fn publication(team_id: &str) -> PublicationLease {
    PublicationLease {
        _guard: team_lease(team_id).read_owned().await,
    }
}

/// Held by a change that revokes trust in published secrets: an incident
/// declaration or a member removal.
pub(crate) async fn exclusive(team_id: &str) -> OwnedRwLockWriteGuard<()> {
    team_lease(team_id).write_owned().await
}

/// Whether a trust-revoking change is queued behind the publications holding the lease.
#[cfg(test)]
pub(crate) fn exclusive_waiting(team_id: &str) -> bool {
    team_lease(team_id).try_read().is_err()
}
