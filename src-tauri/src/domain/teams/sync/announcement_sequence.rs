//! The sequence a device signs into its team blob announcements (ADR 0024).
//!
//! Peers order the announcements of a provider by this sequence, not by the version of the
//! announced blob, which goes back when a device adopts another branch, as when it recovers
//! from a lost fork. The sequence grows strictly on a device, across restarts and clock
//! corrections: each announcement takes the later of the clock in milliseconds and the last
//! sequence plus one, which the device records before signing it.

use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::domain::settings::repository;
use crate::domain::teams::error::Result;

/// Reads the milliseconds elapsed since the Unix epoch.
type Clock = Box<dyn Fn() -> u64 + Send + Sync>;

/// Hands out the sequences of the announcements of this device.
pub struct AnnouncementSequence {
    pool: SqlitePool,
    /// The last sequence handed out, which the settings record too.
    last: Mutex<u64>,
    clock: Clock,
}

impl AnnouncementSequence {
    /// The sequence of the device whose settings `pool` holds, continuing after the last one
    /// they record.
    pub async fn load(pool: SqlitePool) -> Result<Self> {
        Self::load_with_clock(pool, Box::new(now_millis)).await
    }

    async fn load_with_clock(pool: SqlitePool, clock: Clock) -> Result<Self> {
        let last = repository::get_announcement_sequence(&pool).await?;
        Ok(Self {
            pool,
            last: Mutex::new(last),
            clock,
        })
    }

    /// The next sequence to sign, recorded before it is handed out, so that no restart hands
    /// it out again: when the record fails, so does the announcement. It takes no lock but
    /// its own and writes one setting, so that it may run under the team blob lock, as
    /// `persist_and_broadcast` does, as long as no database transaction is open around it.
    pub async fn next(&self) -> Result<u64> {
        let mut last = self.last.lock().await;
        let sequence = (self.clock)().max(last.saturating_add(1));
        repository::set_announcement_sequence(&self.pool, sequence).await?;
        *last = sequence;
        Ok(sequence)
    }
}

/// Milliseconds since the Unix epoch.
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::servers::deployment::shared_tests;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A clock that reads `millis`.
    fn clock(millis: &Arc<AtomicU64>) -> Clock {
        let millis = Arc::clone(millis);
        Box::new(move || millis.load(Ordering::Relaxed))
    }

    #[tokio::test]
    async fn the_sequence_grows_when_the_clock_goes_back_and_across_a_restart() {
        let pool = shared_tests::pool().await;
        let millis = Arc::new(AtomicU64::new(1_000));
        let sequence = AnnouncementSequence::load_with_clock(pool.clone(), clock(&millis))
            .await
            .unwrap();
        assert_eq!(sequence.next().await.unwrap(), 1_000);
        // The clock goes back...
        millis.store(10, Ordering::Relaxed);
        assert_eq!(sequence.next().await.unwrap(), 1_001);
        // ...and the device restarts before it catches up.
        drop(sequence);
        let restarted = AnnouncementSequence::load_with_clock(pool, clock(&millis))
            .await
            .unwrap();
        assert_eq!(restarted.next().await.unwrap(), 1_002);
        // Once the clock runs ahead again, the sequence follows it.
        millis.store(5_000, Ordering::Relaxed);
        assert_eq!(restarted.next().await.unwrap(), 5_000);
    }

    #[tokio::test]
    async fn a_sequence_that_cannot_be_recorded_is_never_handed_out() {
        let pool = shared_tests::pool().await;
        let millis = Arc::new(AtomicU64::new(1_000));
        let sequence = AnnouncementSequence::load_with_clock(pool.clone(), clock(&millis))
            .await
            .unwrap();
        pool.close().await;
        assert!(sequence.next().await.is_err());
        assert_eq!(*sequence.last.lock().await, 0);
    }
}
