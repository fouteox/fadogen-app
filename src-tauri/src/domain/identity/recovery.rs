//! Single-use handoff between the two onboarding commands. A candidate key
//! must never replace a saved identity just because the words were valid.
use age::secrecy::SecretString;
use parking_lot::Mutex;
use std::sync::Arc;
use tokio::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct PendingRecovery {
    key: Mutex<Option<(Instant, SecretString)>>,
}

impl PendingRecovery {
    pub fn clear(&self) {
        self.key.lock().take();
    }

    pub fn stage(self: &Arc<Self>, private_key: String) {
        let deadline = Instant::now() + Duration::from_secs(30);
        *self.key.lock() = Some((deadline, private_key.into()));
        let pending = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            if let Some(pending) = pending.upgrade() {
                pending.expire();
            }
        });
    }

    fn expire(&self) {
        self.key
            .lock()
            .take_if(|(deadline, _)| *deadline <= Instant::now());
    }

    pub fn take(&self) -> Option<SecretString> {
        self.key
            .lock()
            .take()
            .filter(|(deadline, _)| *deadline > Instant::now())
            .map(|(_, key)| key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use age::secrecy::ExposeSecret;

    #[tokio::test]
    async fn only_the_current_attempt_can_be_consumed_once() {
        let pending = Arc::new(PendingRecovery::default());
        pending.stage("first".into());
        pending.clear();
        assert!(pending.take().is_none());
        pending.stage("second".into());
        pending.expire();
        assert_eq!(pending.take().unwrap().expose_secret(), "second");
        assert!(pending.take().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn an_abandoned_candidate_is_cleared_without_another_command() {
        let pending = Arc::new(PendingRecovery::default());
        pending.stage("abandoned".into());
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(31)).await;
        tokio::task::yield_now().await;
        assert!(pending.key.lock().is_none());
    }

    #[test]
    fn expired_candidates_are_unavailable_even_before_the_timer_runs() {
        let pending = PendingRecovery::default();
        *pending.key.lock() = Some((Instant::now(), "expired".into()));
        assert!(pending.take().is_none());
    }
}
