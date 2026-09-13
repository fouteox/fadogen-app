//! Per-team lease between site-secret publication and incident declaration.
//!
//! A publication checks trust, then spends up to minutes creating the Podman secret
//! over SSH. A declaration completing in between would leave that object created
//! after this device knew the scope was compromised. Publications therefore share
//! the lease from their trust check to the end of the remote call, and a declaration
//! holds it exclusively: it waits for the publications in flight, and publications
//! starting meanwhile queue behind it, Tokio's lock being write-preferring, then
//! re-read a state that carries the incident.
//!
//! The lease is taken before the team blob lock, never while holding it. It only
//! serializes this process; other devices learn of an incident through sync.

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

pub(super) async fn declaration(team_id: &str) -> OwnedRwLockWriteGuard<()> {
    team_lease(team_id).write_owned().await
}

/// Whether a declaration is queued behind the publications holding the lease.
#[cfg(test)]
pub(super) fn declaration_waiting(team_id: &str) -> bool {
    team_lease(team_id).try_read().is_err()
}
