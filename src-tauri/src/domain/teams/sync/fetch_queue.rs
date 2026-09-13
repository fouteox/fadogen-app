//! Which announced blobs a team's listener fetches, and when (ADR 0024).
//!
//! A verified announcement waits in a lane. Each member of the team, as the stored copy
//! of this device resolves it, has one lane per kind of blob, and every other identity
//! shares one bounded lane. A stale copy thus still fetches from a member it does not know
//! yet, such as an admin added while the device was away. Every device counts its versions
//! on its own, so two devices of one member may announce different blobs at the same
//! version: a lane keeps one announcement per provider, and a version only replaces or
//! turns away another from the same provider. A lane runs one fetch at a time, a failed
//! fetch is tried again after a capped exponential backoff until the horizon of its kind of
//! blob, and [`super::fetch_gate::FetchGate`] bounds the fetches of every team together.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use iroh::EndpointId;

/// A control-plane signing identity, as the bytes of its Ed25519 public key.
pub(super) type Identity = [u8; 32];

/// Providers a member's lane keeps an announcement for, the least recently announced
/// pushed out first.
const PROVIDERS_PER_LANE: usize = 4;

/// Announcements waiting at once in the shared lane.
const SHARED_CAPACITY: usize = 16;

/// Sources kept for one announced blob.
const SOURCES_PER_BLOB: usize = 4;

/// Floors a listener remembers, the least recently used forgotten first.
const FLOOR_CAPACITY: usize = 256;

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

/// Who announced a blob: the identity that signed the announcement, the kind of blob, and
/// the device named as its provider, whose versions only grow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Origin {
    pub(super) identity: Identity,
    pub(super) kind: Kind,
    pub(super) provider: EndpointId,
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
    /// Whether it runs for the shared lane, which takes the shared place of the device.
    pub(super) shared: bool,
}

/// Names one started fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Ticket {
    pub(super) origin: Origin,
    id: u64,
}

/// How a fetch ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    /// The blob arrived and went through reconciliation, or turned out to be stored
    /// already. `version`, when set, becomes the floor of its origin: the version the blob
    /// authenticated as, for an announcer that the stored copy or the blob itself lists.
    Fetched { version: Option<u64> },
    /// No source delivered it, or reconciling it met an infrastructure failure. Unless
    /// `retry`, its announcement leaves the lane.
    Failed { retry: bool },
}

/// An announcement waiting in a lane.
#[derive(Debug)]
struct Waiting {
    offer: Offer,
    /// When it was announced, from which its horizon runs.
    announced: Instant,
    /// When its origin last announced anything.
    touched: Instant,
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
            touched: now,
            failures: 0,
            due: now,
            running: None,
        }
    }

    /// Takes a new announcement from the same origin. A strictly higher version replaces
    /// this one and returns the id of the fetch it cancels, and new sources for the same
    /// blob join it and make it due at once. Anything else changes nothing.
    fn take(&mut self, offer: Offer, now: Instant) -> Option<u64> {
        self.touched = now;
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

/// Delay before the attempt that follows `failures` failed ones. It doubles at each
/// failure, takes up to a quarter more so that devices failing together do not retry
/// together, and never exceeds the cap.
fn backoff(failures: u32) -> Duration {
    let doubled = RETRY_BASE.saturating_mul(1 << failures.saturating_sub(1).min(20));
    (doubled + doubled.mul_f64(fastrand::f64() / 4.0)).min(RETRY_CAP)
}

/// The highest version fetched and authenticated for one origin, and when it last served.
#[derive(Clone, Copy, Debug)]
struct Floor {
    version: u64,
    used: Instant,
}

/// The announcements of one lane of members, one per provider.
type MemberLane = Vec<(EndpointId, Waiting)>;

/// The lanes of one team's listener.
#[derive(Debug, Default)]
pub(super) struct FetchQueue {
    /// The lanes of the members of the stored copy, by identity and kind.
    members: HashMap<(Identity, Kind), MemberLane>,
    /// The lane of every identity outside the stored copy, one announcement per origin.
    shared: Vec<(Origin, Waiting)>,
    /// Floors by origin, whichever lane its identity belongs to: an announcement at or
    /// below the floor of its origin is a replay.
    floors: HashMap<Origin, Floor>,
    last_id: u64,
}

impl FetchQueue {
    /// Takes a verified announcement from `origin`, which is a member of the stored copy or
    /// not. Returns the tickets of the running fetches it replaces or pushes out, which the
    /// caller aborts.
    pub(super) fn offer(
        &mut self,
        origin: Origin,
        member: bool,
        offer: Offer,
        now: Instant,
    ) -> Vec<Ticket> {
        if let Some(floor) = self.floors.get_mut(&origin) {
            floor.used = now;
            if offer.version <= floor.version {
                return Vec::new();
            }
        }
        if !member {
            if let Some((_, waiting)) = self.shared.iter_mut().find(|(held, _)| *held == origin) {
                return tickets(origin, waiting.take(offer, now));
            }
            return self
                .admit_shared(origin, Waiting::new(offer, now))
                .into_iter()
                .collect();
        }
        let lane = self
            .members
            .entry((origin.identity, origin.kind))
            .or_default();
        if let Some((_, waiting)) = lane
            .iter_mut()
            .find(|(provider, _)| *provider == origin.provider)
        {
            return tickets(origin, waiting.take(offer, now));
        }
        let pushed_out = if lane.len() >= PROVIDERS_PER_LANE {
            push_out(lane).map(|(provider, id)| Ticket {
                origin: Origin { provider, ..origin },
                id,
            })
        } else {
            None
        };
        lane.push((origin.provider, Waiting::new(offer, now)));
        pushed_out.into_iter().collect()
    }

    /// Puts an announcement in the shared lane, pushing out its least recent announcement
    /// when the lane is full. Returns the ticket of the running fetch pushed out, if any.
    fn admit_shared(&mut self, origin: Origin, waiting: Waiting) -> Option<Ticket> {
        let pushed_out = if self.shared.len() >= SHARED_CAPACITY {
            push_out(&mut self.shared).map(|(origin, id)| Ticket { origin, id })
        } else {
            None
        };
        self.shared.push((origin, waiting));
        pushed_out
    }

    /// The fetches due by `now`: the most overdue announcement of each lane that runs no
    /// fetch.
    pub(super) fn start(&mut self, now: Instant) -> Vec<Fetch> {
        let last_id = &mut self.last_id;
        let mut fetches = Vec::new();
        for (&(identity, kind), lane) in &mut self.members {
            if let Some((provider, waiting)) = most_overdue(lane, now) {
                let origin = Origin {
                    identity,
                    kind,
                    provider: *provider,
                };
                fetches.push(begin(last_id, origin, false, waiting));
            }
        }
        if let Some((origin, waiting)) = most_overdue(&mut self.shared, now) {
            let origin = *origin;
            fetches.push(begin(last_id, origin, true, waiting));
        }
        fetches
    }

    /// Records how the fetch of `ticket` ended. A fetched blob that authenticated raises the
    /// floor of its origin, and its announcement leaves the lane. A failed one waits for its
    /// next attempt, unless it may not be retried or that attempt falls past its horizon.
    /// The outcome of a fetch whose announcement left in the meantime changes nothing else.
    pub(super) fn finish(&mut self, ticket: Ticket, outcome: Outcome, now: Instant) {
        let origin = ticket.origin;
        if let Outcome::Fetched {
            version: Some(version),
        } = outcome
        {
            self.raise_floor(origin, version, now);
        }
        if let Some(lane) = self.members.get_mut(&(origin.identity, origin.kind))
            && let Some(position) = lane.iter().position(|(provider, held)| {
                *provider == origin.provider && held.running == Some(ticket.id)
            })
        {
            if lane[position].1.settle(origin.kind, outcome, now) {
                lane.swap_remove(position);
            }
            return;
        }
        if let Some(position) = self
            .shared
            .iter()
            .position(|(held, waiting)| *held == origin && waiting.running == Some(ticket.id))
            && self.shared[position].1.settle(origin.kind, outcome, now)
        {
            self.shared.swap_remove(position);
        }
    }

    /// Settles what `origin` announced before a blob it announced now, which is stored
    /// already at `version`. Its waiting announcement at or below that version leaves its
    /// lane. Settling costs no fetch, so the floor of `origin` rises only if it exists
    /// already or if a lane of members keeps an announcement of that provider: an identity
    /// outside the stored copy gets none. Returns the ticket of the fetch that left, which
    /// the caller aborts.
    pub(super) fn settle_stored(
        &mut self,
        origin: Origin,
        version: u64,
        now: Instant,
    ) -> Vec<Ticket> {
        let mut raise = self.floors.contains_key(&origin);
        let mut left = None;
        if let Some(lane) = self.members.get_mut(&(origin.identity, origin.kind))
            && let Some(position) = lane
                .iter()
                .position(|(provider, _)| *provider == origin.provider)
        {
            raise = true;
            if lane[position].1.offer.version <= version {
                left = Some(lane.swap_remove(position).1);
            }
        } else if let Some(position) = self
            .shared
            .iter()
            .position(|(held, waiting)| *held == origin && waiting.offer.version <= version)
        {
            left = Some(self.shared.swap_remove(position).1);
        }
        if raise {
            self.raise_floor(origin, version, now);
        }
        tickets(origin, left.and_then(|waiting| waiting.running))
    }

    /// When the next waiting announcement falls due, if one waits in a lane that runs no
    /// fetch.
    pub(super) fn next_due(&self) -> Option<Instant> {
        self.members
            .values()
            .filter_map(|lane| earliest(lane))
            .chain(earliest(&self.shared))
            .min()
    }

    /// Moves announcements between lanes once the members of the stored copy change. Those
    /// of an identity that is no longer a member move to the shared lane, and those of an
    /// identity that became one move to its own lanes. A fetch still running for a moved
    /// announcement starts again, in a place of its new sort, while one that `finished`
    /// already keeps its ticket, so that its outcome settles the announcement where it
    /// moved. Floors stay. Returns the tickets of the running fetches that moved, were
    /// replaced or were pushed out, which the caller aborts.
    pub(super) fn reclassify(
        &mut self,
        is_member: impl Fn(&Identity) -> bool,
        finished: impl Fn(&Ticket) -> bool,
    ) -> Vec<Ticket> {
        let mut cancelled = Vec::new();
        let left: Vec<_> = self
            .members
            .keys()
            .filter(|(identity, _)| !is_member(identity))
            .copied()
            .collect();
        for (identity, kind) in left {
            for (provider, mut waiting) in
                self.members.remove(&(identity, kind)).unwrap_or_default()
            {
                let origin = Origin {
                    identity,
                    kind,
                    provider,
                };
                cancelled.extend(restart(origin, &mut waiting, &finished));
                cancelled.extend(self.admit_shared(origin, waiting));
            }
        }
        let (joined, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.shared)
            .into_iter()
            .partition(|(origin, _)| is_member(&origin.identity));
        self.shared = others;
        for (origin, mut waiting) in joined {
            cancelled.extend(restart(origin, &mut waiting, &finished));
            let lane = self
                .members
                .entry((origin.identity, origin.kind))
                .or_default();
            if let Some((_, held)) = lane
                .iter_mut()
                .find(|(provider, _)| *provider == origin.provider)
            {
                if waiting.offer.version > held.offer.version {
                    let replaced = std::mem::replace(held, waiting);
                    cancelled.extend(tickets(origin, replaced.running));
                }
                continue;
            }
            if lane.len() >= PROVIDERS_PER_LANE
                && let Some((provider, id)) = push_out(lane)
            {
                cancelled.push(Ticket {
                    origin: Origin { provider, ..origin },
                    id,
                });
            }
            lane.push((origin.provider, waiting));
        }
        cancelled
    }

    /// Raises the floor of `origin` to `version`. A listener remembers as many floors per
    /// identity and kind as a lane keeps providers, and `FLOOR_CAPACITY` in all, forgetting
    /// the least recently used first.
    fn raise_floor(&mut self, origin: Origin, version: u64, now: Instant) {
        let floor = self
            .floors
            .entry(origin)
            .or_insert(Floor { version, used: now });
        floor.version = floor.version.max(version);
        floor.used = now;
        let same_lane =
            |held: &Origin| held.identity == origin.identity && held.kind == origin.kind;
        if self.floors.keys().filter(|held| same_lane(held)).count() > PROVIDERS_PER_LANE {
            self.forget_least_recent_floor(origin, same_lane);
        }
        if self.floors.len() > FLOOR_CAPACITY {
            self.forget_least_recent_floor(origin, |_| true);
        }
    }

    /// Forgets the least recently used floor among those `among` selects, other than the
    /// floor of `kept`.
    fn forget_least_recent_floor(&mut self, kept: Origin, among: impl Fn(&Origin) -> bool) {
        if let Some(oldest) = self
            .floors
            .iter()
            .filter(|(held, _)| **held != kept && among(held))
            .min_by_key(|(_, floor)| floor.used)
            .map(|(held, _)| *held)
        {
            self.floors.remove(&oldest);
        }
    }
}

/// Takes back the fetch running for `waiting` of `origin`, unless it `finished` already,
/// and returns its ticket, which the caller aborts.
fn restart(
    origin: Origin,
    waiting: &mut Waiting,
    finished: &impl Fn(&Ticket) -> bool,
) -> Option<Ticket> {
    let ticket = Ticket {
        origin,
        id: waiting.running?,
    };
    if finished(&ticket) {
        return None;
    }
    waiting.running = None;
    Some(ticket)
}

/// The ticket of the fetch `id` of `origin`, if one ran.
fn tickets(origin: Origin, id: Option<u64>) -> Vec<Ticket> {
    id.map(|id| Ticket { origin, id }).into_iter().collect()
}

/// Pushes out of `lane` its least recently announced entry, preferring one that no fetch
/// runs for. Returns its key and the id of the fetch it cancels, if one ran.
fn push_out<K>(lane: &mut Vec<(K, Waiting)>) -> Option<(K, u64)> {
    let oldest = lane
        .iter()
        .enumerate()
        .min_by_key(|(_, (_, held))| (held.running.is_some(), held.touched))
        .map(|(position, _)| position)?;
    let (key, held) = lane.swap_remove(oldest);
    held.running.map(|id| (key, id))
}

/// The most overdue announcement of `lane` by `now`, unless a fetch runs for one of them.
fn most_overdue<K>(lane: &mut [(K, Waiting)], now: Instant) -> Option<(&K, &mut Waiting)> {
    if lane.iter().any(|(_, held)| held.running.is_some()) {
        return None;
    }
    lane.iter_mut()
        .filter(|(_, held)| held.due <= now)
        .min_by_key(|(_, held)| held.due)
        .map(|(key, held)| (&*key, held))
}

/// When the earliest announcement of `lane` falls due, unless a fetch runs for one of them.
fn earliest<K>(lane: &[(K, Waiting)]) -> Option<Instant> {
    if lane.iter().any(|(_, held)| held.running.is_some()) {
        return None;
    }
    lane.iter().map(|(_, held)| held.due).min()
}

/// Marks `waiting` as fetched under a new ticket, and returns that fetch.
fn begin(last_id: &mut u64, origin: Origin, shared: bool, waiting: &mut Waiting) -> Fetch {
    *last_id += 1;
    waiting.running = Some(*last_id);
    Fetch {
        ticket: Ticket {
            origin,
            id: *last_id,
        },
        offer: waiting.offer.clone(),
        shared,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEMBER: Identity = [1; 32];
    const OTHER: Identity = [2; 32];

    fn provider(seed: u8) -> EndpointId {
        iroh::SecretKey::from_bytes(&[seed; 32]).public()
    }

    fn origin(identity: Identity, kind: Kind, seed: u8) -> Origin {
        Origin {
            identity,
            kind,
            provider: provider(seed),
        }
    }

    fn offer(version: u64, blob_hash: &str, sources: &[u8]) -> Offer {
        Offer {
            version,
            blob_hash: blob_hash.to_string(),
            size: 1_024,
            sources: sources.iter().map(|seed| provider(*seed)).collect(),
        }
    }

    fn one(fetches: Vec<Fetch>) -> Fetch {
        let [fetch] = fetches.try_into().unwrap();
        fetch
    }

    #[test]
    fn a_member_lane_takes_only_a_version_above_what_its_provider_announced_and_fetched() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::TeamBlob, 1);
        assert!(
            queue
                .offer(from, true, offer(2, "v2", &[1]), now)
                .is_empty()
        );
        let first = one(queue.start(now));
        assert_eq!(first.offer, offer(2, "v2", &[1]));
        // A lower version, or another blob at the same version, changes nothing...
        assert!(
            queue
                .offer(from, true, offer(1, "v1", &[1]), now)
                .is_empty()
        );
        assert!(
            queue
                .offer(from, true, offer(2, "other", &[1]), now)
                .is_empty()
        );
        // ...while a higher one replaces the running fetch.
        assert_eq!(
            queue.offer(from, true, offer(3, "v3", &[1]), now),
            [first.ticket]
        );
        let second = one(queue.start(now));
        queue.finish(first.ticket, Outcome::Fetched { version: Some(2) }, now);
        assert!(
            queue.start(now).is_empty(),
            "a replaced fetch no longer counts"
        );
        queue.finish(second.ticket, Outcome::Fetched { version: Some(3) }, now);
        // The version its blob authenticated turns the same version away when announced again.
        assert!(
            queue
                .offer(from, true, offer(3, "v3", &[2]), now)
                .is_empty()
        );
        assert!(queue.start(now).is_empty());
        assert_eq!(queue.next_due(), None);
    }

    #[test]
    fn versions_compare_within_one_provider_only() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let first_device = origin(MEMBER, Kind::TeamBlob, 1);
        queue.offer(first_device, true, offer(10, "first device", &[1]), now);
        let fetch = one(queue.start(now));
        queue.finish(fetch.ticket, Outcome::Fetched { version: Some(10) }, now);
        // The second device of the member sealed its own v10 apart: it is fetched too.
        let second_device = origin(MEMBER, Kind::TeamBlob, 2);
        queue.offer(second_device, true, offer(10, "second device", &[2]), now);
        assert_eq!(one(queue.start(now)).offer.blob_hash, "second device");
    }

    #[test]
    fn a_member_lane_keeps_its_most_recent_providers() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        for seed in 0..=PROVIDERS_PER_LANE as u8 {
            queue.offer(
                origin(MEMBER, Kind::TeamBlob, seed),
                true,
                offer(1, &format!("provider {seed}"), &[seed]),
                now + Duration::from_millis(seed.into()),
            );
        }
        let lane = &queue.members[&(MEMBER, Kind::TeamBlob)];
        assert_eq!(lane.len(), PROVIDERS_PER_LANE);
        assert!(lane.iter().all(|(held, _)| *held != provider(0)));
    }

    #[test]
    fn a_fetch_sets_its_floor_to_the_version_its_blob_authenticated() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::Tombstone, 1);
        // An announced version its blob does not authenticate leaves no floor...
        queue.offer(from, true, offer(u64::MAX, "lying", &[1]), now);
        let lying = one(queue.start(now));
        queue.finish(lying.ticket, Outcome::Fetched { version: None }, now);
        queue.offer(from, true, offer(4, "v4", &[1]), now);
        let fetch = one(queue.start(now));
        // ...a failed reconciliation leaves none either, and the tombstone is fetched again...
        queue.finish(fetch.ticket, Outcome::Failed { retry: true }, now);
        let retry = one(queue.start(now + RETRY_CAP));
        assert_eq!(retry.offer.version, 4);
        // ...while the version it authenticated turns its replays away.
        queue.finish(retry.ticket, Outcome::Fetched { version: Some(4) }, now);
        queue.offer(from, true, offer(4, "v4", &[1]), now);
        assert!(queue.start(now + RETRY_CAP).is_empty());
    }

    #[test]
    fn a_stored_blob_settles_what_its_provider_announced_before_it() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::TeamBlob, 1);
        queue.offer(from, true, offer(5, "v5", &[1]), now);
        let unreachable = one(queue.start(now));
        queue.finish(unreachable.ticket, Outcome::Failed { retry: true }, now);
        // The provider's v6 is stored already: its v5 is tried no more...
        assert!(queue.settle_stored(from, 6, now).is_empty());
        assert_eq!(queue.next_due(), None);
        // ...and its announcements up to v6 are replays.
        queue.offer(from, true, offer(6, "v6", &[1]), now);
        assert!(queue.start(now).is_empty());
    }

    #[test]
    fn identities_nobody_knows_leave_no_floor_behind() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let unknown = origin(OTHER, Kind::TeamBlob, 1);
        assert!(queue.settle_stored(unknown, 6, now).is_empty());
        queue.offer(unknown, false, offer(2, "junk", &[1]), now);
        let fetch = one(queue.start(now));
        queue.finish(fetch.ticket, Outcome::Fetched { version: None }, now);
        assert!(queue.floors.is_empty());
    }

    #[test]
    fn a_reclassification_aborts_the_fetch_it_replaces_and_keeps_floors() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let admin = origin(OTHER, Kind::Tombstone, 1);
        queue.offer(admin, false, offer(4, "v4", &[1]), now);
        let running = one(queue.start(now));
        assert!(running.shared);
        // A newer announcement reaches the admin's own lane before the shared one moves there.
        queue.offer(admin, true, offer(5, "v5", &[1]), now);
        assert_eq!(
            queue.reclassify(|identity| *identity == OTHER, |_| false),
            [running.ticket]
        );
        assert!(queue.shared.is_empty());
        let fetch = one(queue.start(now));
        assert_eq!((fetch.offer.version, fetch.shared), (5, false));
        queue.finish(fetch.ticket, Outcome::Fetched { version: Some(5) }, now);
        // Once the admin leaves the stored copy, its floor still turns replays away.
        assert!(queue.reclassify(|_| false, |_| false).is_empty());
        queue.offer(admin, false, offer(5, "v5", &[1]), now);
        assert!(queue.start(now).is_empty());
    }

    #[test]
    fn new_sources_for_a_blob_waiting_to_be_retried_make_it_due_at_once() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::TeamBlob, 1);
        queue.offer(from, true, offer(2, "v2", &[1]), now);
        let failed = one(queue.start(now));
        queue.finish(failed.ticket, Outcome::Failed { retry: true }, now);
        assert!(queue.start(now).is_empty());
        assert!(queue.next_due() >= Some(now + RETRY_BASE));
        // The same blob relayed by more neighbors adds them, up to a bound.
        queue.offer(from, true, offer(2, "v2", &[1, 2, 3, 4, 5]), now);
        assert_eq!(one(queue.start(now)).offer, offer(2, "v2", &[1, 2, 3, 4]));
    }

    #[test]
    fn identities_outside_the_stored_copy_share_one_bounded_lane_beside_the_members() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        for seed in 0..=SHARED_CAPACITY {
            queue.offer(
                origin([10 + seed as u8; 32], Kind::TeamBlob, 1),
                false,
                offer(1, &format!("unknown {seed}"), &[1]),
                now + Duration::from_millis(seed as u64),
            );
        }
        let member = origin(MEMBER, Kind::TeamBlob, 1);
        queue.offer(member, true, offer(1, "member", &[1]), now);
        let later = now + Duration::from_secs(1);
        let mut started: Vec<_> = queue
            .start(later)
            .into_iter()
            .map(|fetch| fetch.offer.blob_hash)
            .collect();
        started.sort();
        // The least recent unknown announcement was pushed out, and the shared lane runs one
        // fetch beside the member's.
        assert_eq!(started, ["member", "unknown 1"]);
        assert_eq!(queue.shared.len(), SHARED_CAPACITY);
        assert!(queue.start(later).is_empty());
    }

    #[test]
    fn a_failed_fetch_waits_twice_as_long_each_time_up_to_a_cap() {
        for failures in 1..=20 {
            let doubled = RETRY_BASE.saturating_mul(1 << (failures - 1));
            let delay = backoff(failures);
            assert!(
                doubled.min(RETRY_CAP) <= delay && delay <= (doubled + doubled / 4).min(RETRY_CAP),
                "after {failures} failures: {delay:?}"
            );
        }
    }

    #[test]
    fn a_team_blob_is_retried_for_a_day_and_a_tombstone_for_its_retention() {
        let mut queue = FetchQueue::default();
        let announced = Instant::now();
        let team_blob = origin(MEMBER, Kind::TeamBlob, 1);
        let tombstone = origin(MEMBER, Kind::Tombstone, 1);
        queue.offer(team_blob, true, offer(2, "team blob", &[1]), announced);
        queue.offer(tombstone, true, offer(2, "tombstone", &[1]), announced);
        let fail_due = |queue: &mut FetchQueue, now: Instant| {
            for fetch in queue.start(now) {
                queue.finish(fetch.ticket, Outcome::Failed { retry: true }, now);
            }
        };
        let waiting = |queue: &FetchQueue| -> Vec<String> {
            let mut waiting: Vec<_> = queue
                .members
                .values()
                .flatten()
                .map(|(_, held)| held.offer.blob_hash.clone())
                .collect();
            waiting.sort();
            waiting
        };
        fail_due(&mut queue, announced);
        fail_due(&mut queue, announced + TEAM_BLOB_HORIZON - RETRY_CAP * 2);
        assert_eq!(waiting(&queue), ["team blob", "tombstone"]);
        fail_due(&mut queue, announced + TEAM_BLOB_HORIZON);
        assert_eq!(waiting(&queue), ["tombstone"]);
    }

    #[test]
    fn a_fetch_not_to_retry_leaves_its_lane_while_a_new_announcement_is_fetched() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::TeamBlob, 1);
        queue.offer(from, true, offer(2, "v2", &[1]), now);
        let failed = one(queue.start(now));
        queue.finish(failed.ticket, Outcome::Failed { retry: false }, now);
        assert_eq!(queue.next_due(), None);
        queue.offer(from, true, offer(2, "v2", &[1]), now);
        assert_eq!(one(queue.start(now)).offer.version, 2);
    }

    #[test]
    fn announcements_follow_their_identity_into_and_out_of_the_members() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let new_admin = origin(OTHER, Kind::Tombstone, 1);
        let removed = origin(MEMBER, Kind::TeamBlob, 1);
        queue.offer(new_admin, false, offer(5, "from a new admin", &[1]), now);
        queue.offer(removed, true, offer(2, "from a removed member", &[1]), now);
        // The stored copy now lists OTHER, and no longer MEMBER.
        assert!(
            queue
                .reclassify(|identity| *identity == OTHER, |_| false)
                .is_empty()
        );
        assert!(queue.members.contains_key(&(OTHER, Kind::Tombstone)));
        assert!(!queue.members.contains_key(&(MEMBER, Kind::TeamBlob)));
        let shared: Vec<_> = queue.shared.iter().map(|(held, _)| *held).collect();
        assert_eq!(shared, [removed]);
        let mut lanes: Vec<_> = queue
            .start(now)
            .into_iter()
            .map(|fetch| fetch.shared)
            .collect();
        lanes.sort();
        assert_eq!(lanes, [false, true]);
    }

    #[test]
    fn an_identity_keeps_as_many_floors_per_kind_as_a_lane_keeps_providers() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let member = origin(MEMBER, Kind::TeamBlob, 0);
        queue.raise_floor(member, 1, now);
        // An identity announcing authentic blobs under many providers...
        for seed in 1..=10 {
            let later = now + Duration::from_millis(seed.into());
            queue.raise_floor(origin(OTHER, Kind::TeamBlob, seed), 1, later);
        }
        // ...keeps floors for its most recent providers only...
        let providers: Vec<_> = queue
            .floors
            .keys()
            .filter(|held| held.identity == OTHER)
            .map(|held| held.provider)
            .collect();
        assert_eq!(providers.len(), PROVIDERS_PER_LANE);
        assert!(!providers.contains(&provider(1)));
        // ...and pushes no floor of another identity out.
        assert!(queue.floors.contains_key(&member));
    }

    #[test]
    fn a_running_fetch_that_changes_sort_is_started_again() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let admin = origin(OTHER, Kind::Tombstone, 1);
        queue.offer(admin, false, offer(4, "v4", &[1]), now);
        let shared = one(queue.start(now));
        assert!(shared.shared);
        // Once the stored copy lists the admin, its fetch starts again in a place of the
        // members...
        assert_eq!(
            queue.reclassify(|identity| *identity == OTHER, |_| false),
            [shared.ticket]
        );
        let member = one(queue.start(now));
        assert_eq!((member.offer.version, member.shared), (4, false));
        // ...and back in the shared place once it no longer does.
        assert_eq!(queue.reclassify(|_| false, |_| false), [member.ticket]);
        assert!(one(queue.start(now)).shared);
    }

    #[test]
    fn an_unknown_identity_that_settles_a_stored_blob_leaves_no_floor() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let unknown = origin(OTHER, Kind::TeamBlob, 1);
        // A fresh key announces a bogus blob into the shared lane, then the stored one...
        queue.offer(unknown, false, offer(2, "bogus", &[1]), now);
        assert!(queue.settle_stored(unknown, 6, now).is_empty());
        // ...which settles its waiting announcement without a floor to push others out.
        assert!(queue.shared.is_empty());
        assert!(queue.floors.is_empty());
    }

    #[test]
    fn a_finished_fetch_keeps_its_ticket_when_its_identity_changes_lanes() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let admin = origin(OTHER, Kind::Tombstone, 1);
        queue.offer(admin, false, offer(4, "v4", &[1]), now);
        let finished = one(queue.start(now));
        // Its task ended before the stored copy listed the admin: nothing starts again...
        let moved = queue.reclassify(
            |identity| *identity == OTHER,
            |ticket| *ticket == finished.ticket,
        );
        assert!(moved.is_empty());
        assert!(queue.start(now).is_empty());
        // ...and its outcome settles the announcement in its new lane.
        queue.finish(finished.ticket, Outcome::Fetched { version: Some(4) }, now);
        assert!(queue.members[&(OTHER, Kind::Tombstone)].is_empty());
        assert_eq!(queue.next_due(), None);
    }
}
