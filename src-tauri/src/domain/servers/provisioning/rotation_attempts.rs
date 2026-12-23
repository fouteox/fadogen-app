//! What this launch of the app already tried to rotate.

use std::collections::HashMap;

use parking_lot::Mutex;

/// The team generation each server's last rotation targeted, by server id.
///
/// A rotation writes its own progress and its failure in the team blob, and every
/// write of the blob looks for servers to rotate. An attempt that failed, or that
/// the user cancelled, stays covered for its generation, so that its own writes
/// never start it again: a new removal, a retry by the user, a provisioning that
/// went through or a launch of the app does.
#[derive(Default)]
pub struct RotationAttempts(Mutex<HashMap<String, u64>>);

impl RotationAttempts {
    /// Records that a rotation of `server_id` starts for `generation`.
    pub fn record(&self, server_id: &str, generation: u64) {
        self.0.lock().insert(server_id.to_string(), generation);
    }

    /// Whether a rotation of `server_id` was already tried for `generation`.
    pub fn covers(&self, server_id: &str, generation: u64) -> bool {
        self.0
            .lock()
            .get(server_id)
            .is_some_and(|attempted| *attempted >= generation)
    }

    /// Forgets the attempts on `server_id`, whose host changed since.
    pub fn forget(&self, server_id: &str) {
        self.0.lock().remove(server_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attempt_covers_its_generation_until_a_removal_or_a_new_host_state() {
        let attempts = RotationAttempts::default();
        assert!(!attempts.covers("web", 1), "nothing was tried yet");

        attempts.record("web", 1);
        assert!(attempts.covers("web", 1), "its own writes find it tried");
        assert!(!attempts.covers("other", 1));
        assert!(!attempts.covers("web", 2), "a removal exposes it again");

        attempts.record("web", 2);
        attempts.forget("web");
        assert!(!attempts.covers("web", 2), "the host is worth another try");
    }
}
