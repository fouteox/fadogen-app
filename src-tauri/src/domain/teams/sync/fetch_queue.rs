//! Which announced blobs a team's listener fetches, and when (ADR 0024).
//!
//! A verified announcement waits in a lane. Each member of the team, as the stored copy
//! of this device resolves it, has one lane per kind of blob, and every other identity
//! shares one bounded lane. A stale copy thus still fetches from a member it does not know
//! yet, such as an admin added while the device was away, and unknown identities never
//! hold up the members. A lane runs one fetch at a time and keeps only its most recent
//! announcement. A failed fetch is tried again after a capped exponential backoff, until
//! the horizon of its kind of blob.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use iroh::EndpointId;

/// A control-plane signing identity, as the bytes of its Ed25519 public key.
pub(super) type Identity = [u8; 32];

/// Blob fetches a device runs at once across its teams, so that fetches which stall hold
/// a bounded share of its connections and memory.
pub(super) const CONCURRENT_FETCHES: usize = 4;

/// Announcements waiting at once in the shared lane.
const SHARED_CAPACITY: usize = 16;

/// Sources kept for one announced blob.
const SOURCES_PER_BLOB: usize = 4;

/// Delay before a failed fetch is tried again, doubled at each new failure.
const RETRY_BASE: Duration = Duration::from_secs(1);

/// Longest delay between two attempts at a failed fetch.
const RETRY_CAP: Duration = Duration::from_secs(5 * 60);

/// How long a failed team blob fetch is tried again after its announcement, so that a
/// member gone for good is not called on for as long as a tombstone lasts.
const TEAM_BLOB_HORIZON: Duration = Duration::from_secs(24 * 60 * 60);

/// The kind of blob an announcement offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    /// A team blob, served to every member.
    TeamBlob,
    /// A removal tombstone, served to the member of this device alone.
    Tombstone,
}

impl Kind {
    /// How long a failed fetch of this kind is tried again after its announcement: a day
    /// for a team blob, and as long as its announcer serves a tombstone.
    fn horizon(self) -> Duration {
        match self {
            Self::TeamBlob => TEAM_BLOB_HORIZON,
            Self::Tombstone => super::blob_transfer::TOMBSTONE_RETENTION,
        }
    }
}

/// The blob a verified announcement names, and where to fetch it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Offer {
    pub(super) version: u64,
    pub(super) blob_hash: String,
    /// The size its announcement signs, which bounds what a fetch reads and how long it runs.
    pub(super) size: usize,
    pub(super) sources: Vec<EndpointId>,
}

/// A fetch to start, under the ticket that reports how it ended.
#[derive(Clone, Debug)]
pub(super) struct Fetch {
    pub(super) ticket: Ticket,
    pub(super) offer: Offer,
}

/// Names one started fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Ticket {
    identity: Identity,
    pub(super) kind: Kind,
    id: u64,
}

/// How a fetch ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    /// The blob arrived, or turned out to be stored already.
    Fetched,
    /// No source delivered it. Unless `retry`, its announcement leaves the lane.
    Failed { retry: bool },
}

/// An announcement waiting in a lane.
#[derive(Debug)]
struct Waiting {
    offer: Offer,
    /// When it was announced, from which its horizon runs.
    announced: Instant,
    failures: u32,
    /// When it is fetched next.
    due: Instant,
    /// The id of the fetch running for it.
    running: Option<u64>,
}

impl Waiting {
    fn new(offer: Offer, now: Instant) -> Self {
        Self {
            offer,
            announced: now,
            failures: 0,
            due: now,
            running: None,
        }
    }

    /// Takes a new announcement from the same lane. A strictly higher version replaces
    /// this one and returns the id of the fetch it cancels, and new sources for the same
    /// blob join it and make it due at once. Anything else changes nothing.
    fn take(&mut self, offer: Offer, now: Instant) -> Option<u64> {
        if offer.version > self.offer.version {
            let cancelled = self.running;
            *self = Self::new(offer, now);
            return cancelled;
        }
        if offer.version == self.offer.version && offer.blob_hash == self.offer.blob_hash {
            let known = self.offer.sources.len();
            for source in offer.sources {
                if self.offer.sources.len() < SOURCES_PER_BLOB
                    && !self.offer.sources.contains(&source)
                {
                    self.offer.sources.push(source);
                }
            }
            if self.offer.sources.len() > known && self.running.is_none() {
                self.due = now;
            }
        }
        None
    }

    /// Records how its running fetch ended, and returns whether it leaves its lane.
    fn settle(&mut self, kind: Kind, outcome: Outcome, now: Instant) -> bool {
        self.running = None;
        let Outcome::Failed { retry } = outcome else {
            return true;
        };
        self.failures = self.failures.saturating_add(1);
        self.due = now + backoff(self.failures);
        !retry || self.due > self.announced + kind.horizon()
    }
}

/// Delay before the attempt that follows `failures` failed ones.
fn backoff(failures: u32) -> Duration {
    let delay = RETRY_BASE
        .saturating_mul(1 << failures.saturating_sub(1).min(20))
        .min(RETRY_CAP);
    // Up to a quarter more, so that devices failing together do not retry together.
    delay + delay.mul_f64(fastrand::f64() / 4.0)
}

/// A member's lane for one kind of blob.
#[derive(Debug, Default)]
struct MemberLane {
    waiting: Option<Waiting>,
    /// Highest version fetched in this lane: an announcement at or below it is a replay.
    fetched: u64,
}

/// The lanes of one team's listener.
#[derive(Debug, Default)]
pub(super) struct FetchQueue {
    members: HashMap<(Identity, Kind), MemberLane>,
    /// The lane of every identity outside the stored copy, holding one announcement per
    /// identity and kind.
    shared: Vec<((Identity, Kind), Waiting)>,
    last_id: u64,
}

impl FetchQueue {
    /// Takes a verified announcement of `kind` from `identity`, which is a member of the
    /// stored copy or not. Returns the ticket of the running fetch it replaces, which the
    /// caller aborts.
    pub(super) fn offer(
        &mut self,
        identity: Identity,
        kind: Kind,
        member: bool,
        offer: Offer,
        now: Instant,
    ) -> Option<Ticket> {
        let key = (identity, kind);
        let cancelled = if member {
            let lane = self.members.entry(key).or_default();
            if offer.version <= lane.fetched {
                return None;
            }
            match &mut lane.waiting {
                Some(waiting) => waiting.take(offer, now),
                None => {
                    lane.waiting = Some(Waiting::new(offer, now));
                    None
                }
            }
        } else if let Some((_, waiting)) = self.shared.iter_mut().find(|(held, _)| *held == key) {
            waiting.take(offer, now)
        } else {
            self.admit_shared(key, Waiting::new(offer, now));
            None
        };
        cancelled.map(|id| Ticket { identity, kind, id })
    }

    /// Puts an announcement in the shared lane. A full lane first pushes out its oldest
    /// announcement that is not being fetched.
    fn admit_shared(&mut self, key: (Identity, Kind), waiting: Waiting) {
        if self.shared.len() >= SHARED_CAPACITY
            && let Some(oldest) = self
                .shared
                .iter()
                .enumerate()
                .filter(|(_, (_, held))| held.running.is_none())
                .min_by_key(|(_, (_, held))| held.announced)
                .map(|(position, _)| position)
        {
            self.shared.swap_remove(oldest);
        }
        self.shared.push((key, waiting));
    }

    /// The fetches due by `now`: one per member lane, and one for the shared lane when it
    /// runs none.
    pub(super) fn start(&mut self, now: Instant) -> Vec<Fetch> {
        let last_id = &mut self.last_id;
        let mut fetches = Vec::new();
        for (&(identity, kind), lane) in &mut self.members {
            if let Some(waiting) = &mut lane.waiting
                && waiting.running.is_none()
                && waiting.due <= now
            {
                fetches.push(begin(last_id, identity, kind, waiting));
            }
        }
        if self.shared.iter().all(|(_, held)| held.running.is_none())
            && let Some(((identity, kind), waiting)) = self
                .shared
                .iter_mut()
                .filter(|(_, held)| held.due <= now)
                .min_by_key(|(_, held)| held.due)
        {
            fetches.push(begin(last_id, *identity, *kind, waiting));
        }
        fetches
    }

    /// Records how the fetch of `ticket` ended. A fetched announcement leaves its lane. A
    /// failed one waits for its next attempt, unless it may not be retried or that attempt
    /// falls past its horizon. The outcome of a fetch whose announcement was replaced in
    /// the meantime changes nothing.
    pub(super) fn finish(&mut self, ticket: Ticket, outcome: Outcome, now: Instant) {
        let key = (ticket.identity, ticket.kind);
        if let Some(lane) = self.members.get_mut(&key)
            && let Some(waiting) = lane.waiting.as_mut()
            && waiting.running == Some(ticket.id)
        {
            let version = waiting.offer.version;
            if waiting.settle(ticket.kind, outcome, now) {
                lane.waiting = None;
                if outcome == Outcome::Fetched {
                    lane.fetched = lane.fetched.max(version);
                }
            }
            return;
        }
        if let Some(position) = self
            .shared
            .iter()
            .position(|(held, waiting)| *held == key && waiting.running == Some(ticket.id))
            && self.shared[position].1.settle(ticket.kind, outcome, now)
        {
            self.shared.swap_remove(position);
        }
    }

    /// When the next waiting announcement falls due, if any waits.
    pub(super) fn next_due(&self) -> Option<Instant> {
        let shared_runs = self.shared.iter().any(|(_, held)| held.running.is_some());
        let members = self
            .members
            .values()
            .filter_map(|lane| lane.waiting.as_ref());
        let shared = self
            .shared
            .iter()
            .filter(|_| !shared_runs)
            .map(|(_, held)| held);
        members
            .chain(shared)
            .filter(|waiting| waiting.running.is_none())
            .map(|waiting| waiting.due)
            .min()
    }

    /// Moves announcements between lanes once the members of the stored copy change. Those
    /// of an identity that is no longer a member move to the shared lane, and those of an
    /// identity that became one move to its own lanes. A running fetch keeps its ticket.
    pub(super) fn reclassify(&mut self, is_member: impl Fn(&Identity) -> bool) {
        let left: Vec<_> = self
            .members
            .keys()
            .filter(|(identity, _)| !is_member(identity))
            .copied()
            .collect();
        for key in left {
            if let Some(waiting) = self.members.remove(&key).and_then(|lane| lane.waiting) {
                self.admit_shared(key, waiting);
            }
        }
        let (joined, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.shared)
            .into_iter()
            .partition(|((identity, _), _)| is_member(identity));
        self.shared = others;
        for (key, waiting) in joined {
            let lane = self.members.entry(key).or_default();
            if waiting.offer.version > lane.fetched
                && lane
                    .waiting
                    .as_ref()
                    .is_none_or(|held| held.offer.version < waiting.offer.version)
            {
                lane.waiting = Some(waiting);
            }
        }
    }
}

/// Marks `waiting` as fetched under a new ticket, and returns that fetch.
fn begin(last_id: &mut u64, identity: Identity, kind: Kind, waiting: &mut Waiting) -> Fetch {
    *last_id += 1;
    waiting.running = Some(*last_id);
    Fetch {
        ticket: Ticket {
            identity,
            kind,
            id: *last_id,
        },
        offer: waiting.offer.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEMBER: Identity = [1; 32];
    const OTHER: Identity = [2; 32];

    fn offer(version: u64, blob_hash: &str, sources: &[u8]) -> Offer {
        Offer {
            version,
            blob_hash: blob_hash.to_string(),
            size: 1_024,
            sources: sources
                .iter()
                .map(|seed| iroh::SecretKey::from_bytes(&[*seed; 32]).public())
                .collect(),
        }
    }

    fn one(fetches: Vec<Fetch>) -> Fetch {
        let [fetch] = fetches.try_into().unwrap();
        fetch
    }

    #[test]
    fn a_member_lane_takes_only_a_version_above_what_it_holds_and_fetched() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let member_offer =
            |queue: &mut FetchQueue, offer| queue.offer(MEMBER, Kind::TeamBlob, true, offer, now);
        assert_eq!(member_offer(&mut queue, offer(2, "v2", &[1])), None);
        let first = one(queue.start(now));
        assert_eq!(first.offer, offer(2, "v2", &[1]));
        // A lower version, or another blob at the same version, changes nothing...
        assert_eq!(member_offer(&mut queue, offer(1, "v1", &[1])), None);
        assert_eq!(member_offer(&mut queue, offer(2, "other", &[1])), None);
        // ...while a higher one replaces the running fetch.
        assert_eq!(
            member_offer(&mut queue, offer(3, "v3", &[1])),
            Some(first.ticket)
        );
        let second = one(queue.start(now));
        assert_eq!(second.offer.version, 3);
        queue.finish(first.ticket, Outcome::Fetched, now);
        assert!(
            queue.start(now).is_empty(),
            "a replaced fetch no longer counts"
        );
        queue.finish(second.ticket, Outcome::Fetched, now);
        // A fetched version announced again is a replay.
        assert_eq!(member_offer(&mut queue, offer(3, "v3", &[2])), None);
        assert!(queue.start(now).is_empty());
        assert_eq!(queue.next_due(), None);
    }

    #[test]
    fn new_sources_for_a_blob_waiting_to_be_retried_make_it_due_at_once() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        queue.offer(MEMBER, Kind::TeamBlob, true, offer(2, "v2", &[1]), now);
        let failed = one(queue.start(now));
        queue.finish(failed.ticket, Outcome::Failed { retry: true }, now);
        assert!(queue.start(now).is_empty());
        assert!(queue.next_due() >= Some(now + RETRY_BASE));
        // The same blob relayed by more devices adds them, up to a bound.
        queue.offer(
            MEMBER,
            Kind::TeamBlob,
            true,
            offer(2, "v2", &[1, 2, 3, 4, 5]),
            now,
        );
        assert_eq!(one(queue.start(now)).offer, offer(2, "v2", &[1, 2, 3, 4]));
    }

    #[test]
    fn identities_outside_the_stored_copy_share_one_bounded_lane_beside_the_members() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        for seed in 0..=SHARED_CAPACITY {
            queue.offer(
                [10 + seed as u8; 32],
                Kind::TeamBlob,
                false,
                offer(1, &format!("unknown {seed}"), &[1]),
                now + Duration::from_millis(seed as u64),
            );
        }
        queue.offer(MEMBER, Kind::TeamBlob, true, offer(1, "member", &[1]), now);
        let later = now + Duration::from_secs(1);
        let mut started: Vec<_> = queue
            .start(later)
            .into_iter()
            .map(|fetch| fetch.offer.blob_hash)
            .collect();
        started.sort();
        // The oldest unknown announcement was pushed out, and the shared lane runs one
        // fetch beside the member's.
        assert_eq!(started, ["member", "unknown 1"]);
        assert_eq!(queue.shared.len(), SHARED_CAPACITY);
        assert!(queue.start(later).is_empty());
    }

    #[test]
    fn a_failed_fetch_waits_twice_as_long_each_time_up_to_a_cap() {
        for failures in 1..=20 {
            let expected = RETRY_BASE
                .saturating_mul(1 << (failures - 1))
                .min(RETRY_CAP);
            let delay = backoff(failures);
            assert!(
                expected <= delay && delay <= expected + expected / 4,
                "after {failures} failures: {delay:?}"
            );
        }
    }

    #[test]
    fn a_team_blob_is_retried_for_a_day_and_a_tombstone_for_its_retention() {
        let mut queue = FetchQueue::default();
        let announced = Instant::now();
        queue.offer(
            MEMBER,
            Kind::TeamBlob,
            true,
            offer(2, "team blob", &[1]),
            announced,
        );
        queue.offer(
            MEMBER,
            Kind::Tombstone,
            true,
            offer(2, "tombstone", &[1]),
            announced,
        );
        let fail_due = |queue: &mut FetchQueue, now: Instant| {
            for fetch in queue.start(now) {
                queue.finish(fetch.ticket, Outcome::Failed { retry: true }, now);
            }
        };
        fail_due(&mut queue, announced);
        fail_due(&mut queue, announced + TEAM_BLOB_HORIZON - RETRY_CAP * 2);
        let waiting = |queue: &FetchQueue| -> Vec<String> {
            let mut waiting: Vec<_> = queue
                .members
                .values()
                .filter_map(|lane| lane.waiting.as_ref())
                .map(|waiting| waiting.offer.blob_hash.clone())
                .collect();
            waiting.sort();
            waiting
        };
        assert_eq!(waiting(&queue), ["team blob", "tombstone"]);
        fail_due(&mut queue, announced + TEAM_BLOB_HORIZON);
        assert_eq!(waiting(&queue), ["tombstone"]);
    }

    #[test]
    fn a_fetch_not_to_retry_leaves_its_lane_while_a_new_announcement_is_fetched() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        queue.offer(MEMBER, Kind::TeamBlob, true, offer(2, "v2", &[1]), now);
        let failed = one(queue.start(now));
        queue.finish(failed.ticket, Outcome::Failed { retry: false }, now);
        assert_eq!(queue.next_due(), None);
        queue.offer(MEMBER, Kind::TeamBlob, true, offer(2, "v2", &[1]), now);
        assert_eq!(one(queue.start(now)).offer.version, 2);
    }

    #[test]
    fn announcements_follow_their_identity_into_and_out_of_the_members() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        queue.offer(
            OTHER,
            Kind::Tombstone,
            false,
            offer(5, "from a new admin", &[1]),
            now,
        );
        queue.offer(
            MEMBER,
            Kind::TeamBlob,
            true,
            offer(2, "from a removed member", &[1]),
            now,
        );
        // The stored copy now lists OTHER, and no longer MEMBER.
        queue.reclassify(|identity| *identity == OTHER);
        assert!(queue.members.contains_key(&(OTHER, Kind::Tombstone)));
        assert!(!queue.members.contains_key(&(MEMBER, Kind::TeamBlob)));
        let shared: Vec<_> = queue.shared.iter().map(|(key, _)| *key).collect();
        assert_eq!(shared, [(MEMBER, Kind::TeamBlob)]);
        // Both are still fetched, one in its member lane and one in the shared lane.
        assert_eq!(queue.start(now).len(), 2);
    }
}
