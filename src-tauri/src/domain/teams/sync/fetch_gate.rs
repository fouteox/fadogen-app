//! How many team blob fetches a device runs at once, and for whom (ADR 0024).
//!
//! Each team's listener schedules its own fetches, so the bounds that hold across teams live
//! here: three places for the lanes of members, a single place shared by the shared lanes of
//! every team, and at most one running attempt per signing identity, whatever its teams and
//! kinds of blob. An attempt never keeps a place while it waits for its identity.

use std::collections::HashSet;
use std::sync::Arc;

use tokio::sync::{Notify, Semaphore, SemaphorePermit};

use super::fetch_queue::Identity;

/// Attempts the lanes of members run at once on a device.
const MEMBER_PLACES: usize = 3;

/// The bounds on the team blob fetches of a device, across its teams.
#[derive(Debug)]
pub struct FetchGate {
    members: Semaphore,
    shared: Semaphore,
    /// Identities with an attempt running.
    running: parking_lot::Mutex<HashSet<Identity>>,
    /// Wakes the attempts waiting for an identity once it is released.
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
    /// Waits until an attempt of `identity` holds a place, among the shared lanes when
    /// `shared` or among the lanes of members, and its identity, which no other attempt
    /// holds meanwhile. When the identity is taken, the attempt gives its place back and
    /// waits for a release before trying again.
    pub(super) async fn enter(
        self: &Arc<Self>,
        identity: Identity,
        shared: bool,
    ) -> Option<Entry<'_>> {
        let places = if shared { &self.shared } else { &self.members };
        loop {
            let place = places.acquire().await.ok()?;
            let released = self.released.notified();
            tokio::pin!(released);
            // Registered before the running identities are read, so that a release in
            // between still wakes this attempt.
            released.as_mut().enable();
            if self.running.lock().insert(identity) {
                return Some(Entry {
                    _place: place,
                    _claim: Claim {
                        gate: Arc::clone(self),
                        identity,
                    },
                });
            }
            drop(place);
            released.await;
        }
    }
}

/// The place and the identity one attempt holds, released when it drops, as they are when
/// its fetch is aborted.
pub(super) struct Entry<'a> {
    _place: SemaphorePermit<'a>,
    _claim: Claim,
}

/// An identity held by one attempt, released when dropped.
struct Claim {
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
        let gate = Arc::new(FetchGate::default());
        let first_team = gate.enter([1; 32], true).await.unwrap();
        // The shared lane of another team waits for that place...
        assert!(
            tokio::time::timeout(WAIT, gate.enter([2; 32], true))
                .await
                .is_err()
        );
        // ...while every place of the lanes of members stays free.
        let mut members = Vec::new();
        for seed in 0..MEMBER_PLACES as u8 {
            let entry = tokio::time::timeout(WAIT, gate.enter([10 + seed; 32], false)).await;
            members.push(entry.unwrap().unwrap());
        }
        assert!(
            tokio::time::timeout(WAIT, gate.enter([20; 32], false))
                .await
                .is_err()
        );
        drop(first_team);
        assert!(
            tokio::time::timeout(WAIT, gate.enter([2; 32], true))
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn an_attempt_waits_for_its_identity_without_holding_a_place() {
        let gate = Arc::new(FetchGate::default());
        let running = gate.enter([1; 32], false).await.unwrap();
        let mut waiting = tokio::spawn({
            let gate = Arc::clone(&gate);
            async move { gate.enter([1; 32], false).await.map(|_| ()) }
        });
        // The second attempt of the identity is parked...
        assert!(tokio::time::timeout(WAIT, &mut waiting).await.is_err());
        // ...without a place, so that both places left serve other identities...
        let second = tokio::time::timeout(WAIT, gate.enter([2; 32], false))
            .await
            .expect("a place stays free for another identity");
        let third = tokio::time::timeout(WAIT, gate.enter([3; 32], false))
            .await
            .expect("the waiting attempt holds no place");
        // ...and wakes once the identity is released.
        drop(running);
        let woken = tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .expect("a released identity wakes the attempt waiting for it");
        assert_eq!(woken.unwrap(), Some(()));
        drop((second, third));
    }

    #[tokio::test]
    async fn an_aborted_fetch_releases_its_place_and_identity() {
        let gate = Arc::new(FetchGate::default());
        let (entered, held) = tokio::sync::oneshot::channel();
        let fetch = tokio::spawn({
            let gate = Arc::clone(&gate);
            async move {
                let _entry = gate.enter([1; 32], true).await;
                let _ = entered.send(());
                std::future::pending::<()>().await;
            }
        });
        held.await.unwrap();
        fetch.abort();
        let _ = fetch.await;
        tokio::time::timeout(Duration::from_secs(1), gate.enter([1; 32], true))
            .await
            .expect("an aborted fetch releases its place and identity");
    }

    #[tokio::test]
    async fn an_attempt_waiting_for_a_place_leaves_its_identity_free() {
        let gate = Arc::new(FetchGate::default());
        let other_team = gate.enter([1; 32], true).await.unwrap();
        let mut shared = tokio::spawn({
            let gate = Arc::clone(&gate);
            async move { gate.enter([2; 32], true).await.map(|_| ()) }
        });
        // An attempt of the identity waits for the shared place...
        assert!(tokio::time::timeout(WAIT, &mut shared).await.is_err());
        // ...without its identity, which its attempt in a lane of members takes at once.
        let member = tokio::time::timeout(WAIT, gate.enter([2; 32], false))
            .await
            .expect("an attempt waiting for a place holds no identity");
        drop(member);
        drop(other_team);
        let entered = tokio::time::timeout(Duration::from_secs(1), shared)
            .await
            .expect("the shared place, once free, lets the waiting attempt in");
        assert_eq!(entered.unwrap(), Some(()));
    }
}
