//! One gate per project, for the gestures that move its data.
//!
//! The mode switch lock serializes every project at once, so it is never
//! held across an unbounded operation. The copy of a project's data is one:
//! what must wait for it is that project alone, and this is where it waits.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::{Mutex, OwnedMutexGuard};

/// The gates of the projects a gesture is on, keyed by project id. Always
/// entered before the mode switch lock; who already holds that lock only
/// ever tries.
#[derive(Default)]
pub struct ProjectGates(parking_lot::Mutex<HashMap<String, Arc<Mutex<()>>>>);

impl ProjectGates {
    /// Waits for the gestures already on this project, then keeps the next
    /// ones out for as long as the guard lives.
    pub async fn enter(&self, project_id: &str) -> OwnedMutexGuard<()> {
        self.gate(project_id).lock_owned().await
    }

    /// The same without waiting, `None` while a gesture is on this project.
    pub fn try_enter(&self, project_id: &str) -> Option<OwnedMutexGuard<()>> {
        self.gate(project_id).try_lock_owned().ok()
    }

    fn gate(&self, project_id: &str) -> Arc<Mutex<()>> {
        let mut gates = self.0.lock();
        // A gate nobody holds nor waits for is remembered by this map alone.
        gates.retain(|_, gate| Arc::strong_count(gate) > 1);
        gates.entry(project_id.to_string()).or_default().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_gate_keeps_the_gestures_of_its_own_project_out() {
        let gates = ProjectGates::default();
        let held = gates.enter("a").await;
        assert!(gates.try_enter("a").is_none());
        assert!(gates.try_enter("b").is_some());
        drop(held);
        assert!(gates.try_enter("a").is_some());
    }

    #[tokio::test]
    async fn a_gesture_waiting_at_a_gate_keeps_it() {
        // The map forgets the gates nobody uses: one a gesture waits for is
        // in use, and forgetting it would let a third gesture in beside it.
        let gates = Arc::new(ProjectGates::default());
        let held = gates.enter("a").await;
        let mut waiting = std::pin::pin!(gates.enter("a"));
        assert!(
            futures_lite::future::poll_once(&mut waiting)
                .await
                .is_none()
        );
        drop(held);
        assert!(gates.try_enter("b").is_some());
        let entered = waiting.await;
        assert!(gates.try_enter("a").is_none());
        drop(entered);
    }
}
