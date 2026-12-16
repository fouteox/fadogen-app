use super::*;

impl Waiting {
    pub(super) fn new(offer: Offer, announced: Instant, now: Instant) -> Self {
        Self {
            offer,
            announced,
            touched: now,
            failures: 0,
            due: now,
            running: None,
        }
    }

    /// Takes a new announcement of `kind` from the same origin, whose horizon starts at
    /// `announced`. Another blob under a strictly higher sequence replaces this one and
    /// returns the id of the fetch it cancels. A newer announcement of the same blob keeps its
    /// fetch and refreshes its sequence. It restarts the horizon of a team blob, but not the
    /// horizon of a tombstone, which its provider serves only until its retention ends,
    /// however often it announces it again. New sources join it and make it due at once.
    /// Anything else changes nothing.
    pub(super) fn take(
        &mut self,
        kind: Kind,
        offer: Offer,
        announced: Instant,
        now: Instant,
    ) -> Option<u64> {
        self.touched = now;
        if offer.blob_hash != self.offer.blob_hash {
            if offer.sequence <= self.offer.sequence {
                return None;
            }
            let cancelled = self.running;
            *self = Self::new(offer, announced, now);
            return cancelled;
        }
        if offer.sequence > self.offer.sequence {
            self.offer.sequence = offer.sequence;
            if kind == Kind::TeamBlob {
                self.announced = now;
            }
        }
        let known = self.offer.sources.len();
        for source in offer.sources {
            if self.offer.sources.len() < SOURCES_PER_BLOB && !self.offer.sources.contains(&source)
            {
                self.offer.sources.push(source);
            }
        }
        if self.offer.sources.len() > known && self.running.is_none() {
            self.due = now;
        }
        None
    }

    /// Records how its running fetch ended, and returns whether it leaves its lane. `retry`
    /// is `None` for a fetched blob, and says for a failed fetch whether it may be tried
    /// again.
    pub(super) fn settle(&mut self, kind: Kind, retry: Option<bool>, now: Instant) -> bool {
        self.running = None;
        let Some(retry) = retry else {
            return true;
        };
        self.failures = self.failures.saturating_add(1);
        self.due = now + backoff(self.failures);
        !retry || self.due > self.announced + kind.horizon()
    }
}

/// Delay before the attempt that follows `failures` failed ones. It doubles at each
/// failure, takes up to a quarter more so that devices failing together do not retry
/// together, and never exceeds the cap.
pub(super) fn backoff(failures: u32) -> Duration {
    let doubled = RETRY_BASE.saturating_mul(1 << failures.saturating_sub(1).min(20));
    (doubled + doubled.mul_f64(fastrand::f64() / 4.0)).min(RETRY_CAP)
}
