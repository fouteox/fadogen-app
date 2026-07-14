//! Per-team serialization of the encrypted blob's read-modify-write.
//!
//! Every team mutation (command-driven `mutate_as_admin` and the hand-rolled
//! admin paths, plus the gossip listener's apply/merge) reads the current blob,
//! computes the next version in memory, and writes it back. None of that is one
//! SQL transaction and the version lives *inside* the encrypted blob, so there is
//! no row-level CAS to lean on. Two writers that both read version N before
//! either persists would both mint N+1 and the second commit would silently
//! clobber the first (a lost update affecting the whole team blob).
//!
//! Acquiring [`lock`] for the entire read-modify-write makes those transitions
//! strictly serial *per team*. A process-global lazy keyed registry keeps this
//! reachable identically by the per-command `TeamService` and the deeply-spawned
//! listener task, with no Tauri/`AppState` plumbing — the same `OnceLock` idiom
//! used elsewhere in `infra`, and the same `parking_lot::Mutex<HashMap<..>>`
//! keyed-registry shape as the provisioning single-flight guard.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use tokio::sync::{Mutex, OwnedMutexGuard};

type Registry = parking_lot::Mutex<HashMap<String, Arc<Mutex<()>>>>;

static BLOB_LOCKS: OnceLock<Registry> = OnceLock::new();

fn registry() -> &'static Registry {
    BLOB_LOCKS.get_or_init(|| parking_lot::Mutex::new(HashMap::new()))
}

/// Acquires the serialization lock for `team_id`, held for the full
/// read-modify-write of that team's blob.
///
/// Lock-ordering invariant: this is the OUTER lock. Never acquire the sync
/// `blob_versions`/`topics` `RwLock`s before this one, and never hold two team
/// locks at once.
pub async fn lock(team_id: &str) -> OwnedMutexGuard<()> {
    // Scope the synchronous registry guard to the get-or-insert so it is dropped
    // before the `.await` — a `parking_lot` lock must never be held across one.
    let team_lock = {
        let mut map = registry().lock();
        map.entry(team_id.to_string()).or_default().clone()
    };
    team_lock.lock_owned().await
}

// ---------------------------------------------------------------------------
// Test-only deterministic pause seam.
//
// Forces the read→read→write→write interleaving without relying on timing, so
// the lost-update regression test is deterministic. Compiled out of release
// builds — zero production overhead. Kept as module-level `#[cfg(test)]` items
// (not a submodule) to avoid trailing items after a test module.
// ---------------------------------------------------------------------------

/// One-shot pause: `(reached, resume)`. The first task to hit [`test_pause`] for
/// a team notifies `reached`, then waits on `resume`.
#[cfg(test)]
type Pause = (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

#[cfg(test)]
static PAUSES: OnceLock<parking_lot::Mutex<HashMap<String, Pause>>> = OnceLock::new();

#[cfg(test)]
fn pauses() -> &'static parking_lot::Mutex<HashMap<String, Pause>> {
    PAUSES.get_or_init(|| parking_lot::Mutex::new(HashMap::new()))
}

/// Arms a one-shot pause for `team_id`. The entry is consumed on first use, so
/// later tasks pass straight through (no deadlock).
#[cfg(test)]
pub(crate) fn test_pause_arm(team_id: &str) -> Pause {
    let pause: Pause = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    pauses().lock().insert(team_id.to_string(), pause.clone());
    pause
}

/// Parks the caller if a pause is armed for `team_id`, until `resume` fires.
#[cfg(test)]
pub(crate) async fn test_pause(team_id: &str) {
    let entry = pauses().lock().remove(team_id);
    if let Some((reached, resume)) = entry {
        reached.notify_one();
        resume.notified().await;
    }
}
