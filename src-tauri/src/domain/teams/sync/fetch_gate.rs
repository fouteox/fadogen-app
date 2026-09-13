//! How many team blob fetches a device runs at once, and for whom (ADR 0024).
//!
//! Each team's listener schedules its own fetches, so the bounds that hold across teams live
//! here: three places for the lanes of members, a single place shared by the shared lanes of
//! every team, and at most one running fetch per signing identity, whatever its teams and
//! kinds of blob.

use std::collections::HashSet;
use std::sync::Arc;

use tokio::sync::{Notify, Semaphore, SemaphorePermit};

use super::fetch_queue::Identity;

/// Fetches the lanes of members run at once on a device.
const MEMBER_PLACES: usize = 3;

/// The bounds on the team blob fetches of a device, across its teams.
#[derive(Debug)]
pub struct FetchGate {
    members: Semaphore,
    shared: Semaphore,
    /// Identities with a fetch running.
    running: parking_lot::Mutex<HashSet<Identity>>,
    /// Wakes the fetches waiting for an identity once it is released.
    released: Notify,
}

impl Default for FetchGate {
    fn default() -> Self {
        Self {
            members: Semaphore::new(MEMBER_PLACES),
            shared: Semaphore::new(1),
            running: parking_lot::Mutex::default(),
            released: Notify::new(),
        }
    }
}

impl FetchGate {
    /// Waits until no other fetch of `identity` runs on the device, then holds the identity
    /// until the returned claim drops, as it does when its fetch is aborted.
    pub(super) async fn claim(self: &Arc<Self>, identity: Identity) -> Claim {
        loop {
            let released = self.released.notified();
            tokio::pin!(released);
            // Registered before the running identities are read, so that a release in
            // between still wakes this fetch.
            released.as_mut().enable();
            if self.running.lock().insert(identity) {
                return Claim {
                    gate: Arc::clone(self),
                    identity,
                };
            }
            released.await;
        }
    }

    /// Waits for a place among the shared lanes when `shared`, or among the lanes of members.
    pub(super) async fn place(&self, shared: bool) -> Option<SemaphorePermit<'_>> {
        let places = if shared { &self.shared } else { &self.members };
        places.acquire().await.ok()
    }
}

/// An identity held by one running fetch, released when dropped.
pub(super) struct Claim {
    gate: Arc<FetchGate>,
    identity: Identity,
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.gate.running.lock().remove(&self.identity);
        self.gate.released.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const WAIT: Duration = Duration::from_millis(50);

    #[tokio::test]
    async fn the_shared_lanes_of_every_team_take_one_place_beside_the_member_fetches() {
        let gate = FetchGate::default();
        let first_team = gate.place(true).await.unwrap();
        // The shared lane of another team waits for that place...
        assert!(tokio::time::timeout(WAIT, gate.place(true)).await.is_err());
        // ...while every place of the lanes of members stays free.
        let mut members = Vec::new();
        for _ in 0..MEMBER_PLACES {
            let place = tokio::time::timeout(WAIT, gate.place(false)).await;
            members.push(place.unwrap().unwrap());
        }
        assert!(tokio::time::timeout(WAIT, gate.place(false)).await.is_err());
        drop(first_team);
        assert!(tokio::time::timeout(WAIT, gate.place(true)).await.is_ok());
    }

    #[tokio::test]
    async fn one_fetch_at_a_time_runs_per_signing_identity() {
        let gate = Arc::new(FetchGate::default());
        let claim = gate.claim([1; 32]).await;
        assert!(
            tokio::time::timeout(WAIT, gate.claim([1; 32]))
                .await
                .is_err()
        );
        let _other = tokio::time::timeout(WAIT, gate.claim([2; 32]))
            .await
            .expect("another identity runs at once");
        let waiting = tokio::spawn({
            let gate = Arc::clone(&gate);
            async move {
                gate.claim([1; 32]).await;
            }
        });
        drop(claim);
        tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .expect("a released identity wakes the fetch waiting for it")
            .unwrap();
    }

    #[tokio::test]
    async fn an_aborted_fetch_releases_its_identity_for_the_next() {
        let gate = Arc::new(FetchGate::default());
        let (claimed, held) = tokio::sync::oneshot::channel();
        let fetch = tokio::spawn({
            let gate = Arc::clone(&gate);
            async move {
                let _claim = gate.claim([1; 32]).await;
                let _ = claimed.send(());
                std::future::pending::<()>().await;
            }
        });
        held.await.unwrap();
        fetch.abort();
        let _ = fetch.await;
        tokio::time::timeout(Duration::from_secs(1), gate.claim([1; 32]))
            .await
            .expect("an aborted fetch releases its identity");
    }
}
