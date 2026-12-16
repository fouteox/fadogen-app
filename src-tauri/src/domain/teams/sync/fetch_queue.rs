//! Which announced blobs a team's listener fetches, and when (ADR 0024).
//!
//! A verified announcement waits in a lane. Each member of the team, as the stored copy
//! of this device resolves it, has one lane per kind of blob, and every other identity
//! shares one bounded lane. A stale copy thus still fetches from a member it does not know
//! yet, such as an admin added while the device was away. The version of a blob does not
//! order announcements: it goes back when a device adopts another branch, and two devices
//! of one member may announce different blobs at the same version. The sequence their
//! provider signs orders them instead, and a lane keeps one announcement per provider. A
//! lane runs one fetch at a time, a failed fetch is tried again after a capped exponential
//! backoff until the horizon of its kind of blob, and [`super::fetch_gate::FetchGate`]
//! bounds the fetches of every team together.

use std::collections::{HashMap, VecDeque};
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
    /// How long a failed fetch of this kind is tried again: a day from the announcement of a
    /// team blob, and for a tombstone as long as its announcer serves it, from the first
    /// announcement of it that a lane saw.
    fn horizon(self) -> Duration {
        match self {
            Self::TeamBlob => TEAM_BLOB_HORIZON,
            Self::Tombstone => super::blob_transfer::TOMBSTONE_RETENTION,
        }
    }
}

/// Who announced a blob: the identity that signed the announcement, the kind of blob, and
/// the device named as its provider, whose sequence orders its announcements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Origin {
    pub(super) identity: Identity,
    pub(super) kind: Kind,
    pub(super) provider: EndpointId,
}

/// The blob a verified announcement names, and where to fetch it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Offer {
    /// The sequence of the announcement, which orders it among those of its provider.
    pub(super) sequence: u64,
    /// The version of the blob, which only reconciliation reads.
    pub(super) version: u64,
    pub(super) blob_hash: String,
    /// The size its announcement signs, which bounds what a fetch reads and how long it runs.
    pub(super) size: usize,
    pub(super) sources: Vec<EndpointId>,
}

/// The announcement a floor remembers: its sequence and the blob it named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Seen {
    pub(super) sequence: u64,
    pub(super) blob_hash: String,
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    /// The blob arrived and went to reconciliation. `floor`, when set, becomes the floor of
    /// its origin: the listener sets it for an authenticated blob whose announcer the stored
    /// copy or the blob itself lists. Without a floor, fetching the same blob again would
    /// change nothing while the stored copy stays the same: it did not authenticate,
    /// reconciliation cannot process it, or neither it nor the stored copy lists its
    /// announcer. Every announcement of that blob as that kind, under any version and
    /// waiting ones included, is then turned away until the horizon of its kind or until the
    /// stored copy changes.
    Fetched { floor: Option<Seen> },
    /// The blob authenticated, but its announcement named another version than the
    /// `signed` one, so that reconciliation ignored it. Only the announcements of that blob
    /// as that kind under another version are turned away, waiting ones included, since
    /// they would be ignored the same way, while one under the signed version still passes.
    Misversioned { signed: u64 },
    /// The blob is stored already, so that fetching it again changes nothing. Its
    /// announcement leaves the lane.
    Stored,
    /// No source delivered it, or reconciling it met an infrastructure failure. Unless
    /// `retry`, its announcement leaves the lane.
    Failed { retry: bool },
}

/// An announcement waiting in a lane.
#[derive(Debug)]
struct Waiting {
    offer: Offer,
    /// When its horizon starts: its announcement for a team blob, and for a tombstone the
    /// first announcement of it that a lane saw.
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
    fn new(offer: Offer, announced: Instant, now: Instant) -> Self {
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
    fn take(&mut self, kind: Kind, offer: Offer, announced: Instant, now: Instant) -> Option<u64> {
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
    fn settle(&mut self, kind: Kind, retry: Option<bool>, now: Instant) -> bool {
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
fn backoff(failures: u32) -> Duration {
    let doubled = RETRY_BASE.saturating_mul(1 << failures.saturating_sub(1).min(20));
    (doubled + doubled.mul_f64(fastrand::f64() / 4.0)).min(RETRY_CAP)
}

/// The floor of one origin: the highest sequence of its announcements that were fetched,
/// settled, or turned away by the floor, the digests of the last blobs fetched or settled
/// from it, and when the floor last served.
#[derive(Clone, Debug)]
struct Floor {
    sequence: u64,
    /// Digests of the last blobs fetched or settled from the origin, as many as a lane keeps
    /// providers at most, since a provider announces each of its tombstones again in turn.
    blob_hashes: VecDeque<String>,
    used: Instant,
}

/// The last tombstones of one origin, each with when a lane first saw its announcement, and
/// when this record last served.
#[derive(Clone, Debug)]
struct FirstSeen {
    tombstones: VecDeque<(String, Instant)>,
    used: Instant,
}

/// Until when the lanes turn a blob away, and under which versions.
#[derive(Clone, Copy, Debug)]
struct TurnedAway {
    ends: Instant,
    /// The only version announcements of the blob still pass under, when the blob
    /// authenticated but was announced under another one, and none otherwise.
    signed: Option<u64>,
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
    /// Floors by origin, whichever lane its identity belongs to: an announcement at or below
    /// the sequence of its origin's floor is a replay, and an announcement of a blob the
    /// floor names has nothing new to fetch.
    floors: HashMap<Origin, Floor>,
    /// When a lane first saw each of the last tombstones of an origin whose identity the
    /// stored copy lists, so that a tombstone announced again, even in turn with another
    /// one, keeps the horizon of its first announcement.
    first_seen: HashMap<Origin, FirstSeen>,
    /// The same for the origins of every other identity, bounded apart like the shared lane,
    /// so that a flood of unknown identities never evicts what the members recorded.
    shared_first_seen: HashMap<Origin, FirstSeen>,
    /// The blobs a lane of members fetched without a floor, by digest and kind, each turned
    /// away until the horizon of its kind, since fetching one again would change nothing
    /// while the stored copy stays the same.
    turned_away: HashMap<(String, Kind), TurnedAway>,
    /// The same for the shared lane, bounded apart like it, so that a flood of unknown
    /// identities never evicts what the lanes of members turned away.
    shared_turned_away: HashMap<(String, Kind), TurnedAway>,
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
        if self.turns_away(&offer, origin.kind, now) {
            return Vec::new();
        }
        if let Some(floor) = self.floors.get_mut(&origin) {
            floor.used = now;
            if offer.sequence <= floor.sequence || floor.blob_hashes.contains(&offer.blob_hash) {
                floor.sequence = floor.sequence.max(offer.sequence);
                return Vec::new();
            }
        }
        let announced = self.horizon_start(origin, member, &offer.blob_hash, now);
        if !member {
            if let Some((_, waiting)) = self.shared.iter_mut().find(|(held, _)| *held == origin) {
                return tickets(origin, waiting.take(origin.kind, offer, announced, now));
            }
            return self
                .admit_shared(origin, Waiting::new(offer, announced, now))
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
            return tickets(origin, waiting.take(origin.kind, offer, announced, now));
        }
        let pushed_out = if lane.len() >= PROVIDERS_PER_LANE {
            push_out(lane).map(|(provider, id)| Ticket {
                origin: Origin { provider, ..origin },
                id,
            })
        } else {
            None
        };
        lane.push((origin.provider, Waiting::new(offer, announced, now)));
        pushed_out.into_iter().collect()
    }

    /// When the horizon of the blob `blob_hash` that `origin` announces starts: now for a team
    /// blob, and for a tombstone when a lane first saw its announcement. A listener remembers
    /// the last tombstones of as many origins per identity as a lane keeps providers, and of
    /// `FLOOR_CAPACITY` origins in all for identities that are a `member`, but of
    /// `SHARED_CAPACITY` origins apart for every other identity, forgetting the least
    /// recently used first. A record kept apart joins those of members once its identity is
    /// one, and the record of a former member stays among them.
    fn horizon_start(
        &mut self,
        origin: Origin,
        member: bool,
        blob_hash: &str,
        now: Instant,
    ) -> Instant {
        if origin.kind == Kind::TeamBlob {
            return now;
        }
        if member && let Some(kept) = self.shared_first_seen.remove(&origin) {
            self.first_seen.insert(origin, kept);
        }
        let (records, capacity) = if member || self.first_seen.contains_key(&origin) {
            (&mut self.first_seen, FLOOR_CAPACITY)
        } else {
            (&mut self.shared_first_seen, SHARED_CAPACITY)
        };
        let record = records.entry(origin).or_insert_with(|| FirstSeen {
            tombstones: VecDeque::new(),
            used: now,
        });
        record.used = now;
        if let Some((_, seen)) = record.tombstones.iter().find(|(held, _)| held == blob_hash) {
            return *seen;
        }
        record.tombstones.push_back((blob_hash.to_string(), now));
        if record.tombstones.len() > PROVIDERS_PER_LANE {
            record.tombstones.pop_front();
        }
        let same_identity = |held: &Origin| held.identity == origin.identity;
        if records.keys().filter(|held| same_identity(held)).count() > PROVIDERS_PER_LANE {
            forget_least_recent(records, origin, same_identity, |record| record.used);
        }
        if records.len() > capacity {
            forget_least_recent(records, origin, |_| true, |record| record.used);
        }
        now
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

    /// Records how the fetch of `ticket` ended. A blob fetched with a floor raises the floor
    /// of its origin, and its announcement leaves the lane. A blob fetched without one leaves
    /// it too, and every lane turns that blob away until its turn ends, under any version, or
    /// under every version but the signed one of a misversioned blob. A blob stored already
    /// leaves it as well. A failed one waits for its next attempt, unless it may not be
    /// retried or that attempt falls past its horizon. The outcome of a fetch whose
    /// announcement left in the meantime changes nothing else.
    pub(super) fn finish(&mut self, ticket: Ticket, outcome: Outcome, now: Instant) {
        let origin = ticket.origin;
        let (retry, turn) = match outcome {
            Outcome::Fetched { floor: Some(seen) } => {
                self.raise_floor(origin, seen, now);
                (None, None)
            }
            Outcome::Fetched { floor: None } => (None, Some(None)),
            Outcome::Misversioned { signed } => (None, Some(Some(signed))),
            Outcome::Stored => (None, None),
            Outcome::Failed { retry } => (Some(retry), None),
        };
        if let Some(lane) = self.members.get_mut(&(origin.identity, origin.kind))
            && let Some(position) = lane.iter().position(|(provider, held)| {
                *provider == origin.provider && held.running == Some(ticket.id)
            })
        {
            let blob_hash = turn.map(|_| lane[position].1.offer.blob_hash.clone());
            if lane[position].1.settle(origin.kind, retry, now) {
                lane.swap_remove(position);
            }
            if let (Some(blob_hash), Some(signed)) = (blob_hash, turn) {
                self.turn_away(blob_hash, origin.kind, true, signed, now);
            }
            return;
        }
        if let Some(position) = self
            .shared
            .iter()
            .position(|(held, waiting)| *held == origin && waiting.running == Some(ticket.id))
        {
            let blob_hash = turn.map(|_| self.shared[position].1.offer.blob_hash.clone());
            if self.shared[position].1.settle(origin.kind, retry, now) {
                self.shared.swap_remove(position);
            }
            if let (Some(blob_hash), Some(signed)) = (blob_hash, turn) {
                self.turn_away(blob_hash, origin.kind, false, signed, now);
            }
        }
    }

    /// Whether the announcement `offer` of `kind` is turned away past `now`: its blob is
    /// turned away as that kind, under any version or under every version but the signed one.
    fn turns_away(&self, offer: &Offer, kind: Kind, now: Instant) -> bool {
        let key = (offer.blob_hash.clone(), kind);
        [&self.turned_away, &self.shared_turned_away]
            .into_iter()
            .filter_map(|turned_away| turned_away.get(&key))
            .any(|turn| turn.ends > now && turn.signed != Some(offer.version))
    }

    /// Turns the blob `blob_hash` away as `kind` until the horizon of that kind, under any
    /// version, or under every version but `signed` for a misversioned blob, for a lane of
    /// members when `member`, and for the shared lane otherwise. It drops the waiting
    /// announcements it turns away that run no fetch, in every lane, so that none of them
    /// starts one. A turn under any version replaces one that spares a signed version. A
    /// listener remembers `FLOOR_CAPACITY` turns for the lanes of members and
    /// `SHARED_CAPACITY` apart for the shared lane, forgetting first the one that ends first.
    fn turn_away(
        &mut self,
        blob_hash: String,
        kind: Kind,
        member: bool,
        signed: Option<u64>,
        now: Instant,
    ) {
        let kept = |held_kind: Kind, held: &Waiting| {
            held.running.is_some()
                || held_kind != kind
                || held.offer.blob_hash != blob_hash
                || signed == Some(held.offer.version)
        };
        for (&(_, lane_kind), lane) in &mut self.members {
            lane.retain(|(_, held)| kept(lane_kind, held));
        }
        self.shared
            .retain(|(held, waiting)| kept(held.kind, waiting));
        let (turned_away, capacity) = if member {
            (&mut self.turned_away, FLOOR_CAPACITY)
        } else {
            (&mut self.shared_turned_away, SHARED_CAPACITY)
        };
        turned_away.retain(|_, turn| turn.ends > now);
        let turn = turned_away
            .entry((blob_hash, kind))
            .or_insert(TurnedAway { ends: now, signed });
        turn.ends = now + kind.horizon();
        if signed.is_none() {
            turn.signed = None;
        }
        while turned_away.len() > capacity {
            let Some(first_to_end) = turned_away
                .iter()
                .min_by_key(|(_, turn)| turn.ends)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            turned_away.remove(&first_to_end);
        }
    }

    /// Settles what `origin` announced before `seen`, its announcement of a blob stored
    /// already. Its waiting announcement at or below that sequence leaves its lane. Settling
    /// costs no fetch, so the floor of `origin` rises only if it exists already or if a lane
    /// of members keeps an announcement of that provider: an identity outside the stored
    /// copy gets none. Returns the ticket of the fetch that left, which the caller aborts.
    pub(super) fn settle_stored(
        &mut self,
        origin: Origin,
        seen: Seen,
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
            if lane[position].1.offer.sequence <= seen.sequence {
                left = Some(lane.swap_remove(position).1);
            }
        } else if let Some(position) = self
            .shared
            .iter()
            .position(|(held, waiting)| *held == origin && waiting.offer.sequence <= seen.sequence)
        {
            left = Some(self.shared.swap_remove(position).1);
        }
        if raise {
            self.raise_floor(origin, seen, now);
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
    /// moved. Floors stay, while the blobs turned away are forgotten, since the new copy may
    /// take them up differently, as when a received rotation brings the key one lacked.
    /// Returns the tickets of the running fetches that moved, were replaced or were pushed
    /// out, which the caller aborts.
    pub(super) fn reclassify(
        &mut self,
        is_member: impl Fn(&Identity) -> bool,
        finished: impl Fn(&Ticket) -> bool,
    ) -> Vec<Ticket> {
        self.turned_away.clear();
        self.shared_turned_away.clear();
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
                if waiting.offer.sequence > held.offer.sequence {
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

    /// Raises the floor of `origin` to the sequence of `seen` when higher, and adds its blob
    /// to the last ones the floor names. A listener remembers as many floors per identity and
    /// kind as a lane keeps providers, and `FLOOR_CAPACITY` in all, forgetting the least
    /// recently used first.
    fn raise_floor(&mut self, origin: Origin, seen: Seen, now: Instant) {
        let floor = self.floors.entry(origin).or_insert_with(|| Floor {
            sequence: seen.sequence,
            blob_hashes: VecDeque::new(),
            used: now,
        });
        floor.used = now;
        floor.sequence = floor.sequence.max(seen.sequence);
        if !floor.blob_hashes.contains(&seen.blob_hash) {
            floor.blob_hashes.push_back(seen.blob_hash);
            if floor.blob_hashes.len() > PROVIDERS_PER_LANE {
                floor.blob_hashes.pop_front();
            }
        }
        let same_lane =
            |held: &Origin| held.identity == origin.identity && held.kind == origin.kind;
        if self.floors.keys().filter(|held| same_lane(held)).count() > PROVIDERS_PER_LANE {
            forget_least_recent(&mut self.floors, origin, same_lane, |floor| floor.used);
        }
        if self.floors.len() > FLOOR_CAPACITY {
            forget_least_recent(&mut self.floors, origin, |_| true, |floor| floor.used);
        }
    }
}

/// Forgets, among the entries of `map` that `among` selects other than the entry of `kept`,
/// the one `used` reads as the least recently used.
fn forget_least_recent<V>(
    map: &mut HashMap<Origin, V>,
    kept: Origin,
    among: impl Fn(&Origin) -> bool,
    used: impl Fn(&V) -> Instant,
) {
    if let Some(oldest) = map
        .iter()
        .filter(|(held, _)| **held != kept && among(held))
        .min_by_key(|(_, value)| used(value))
        .map(|(held, _)| *held)
    {
        map.remove(&oldest);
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

    /// An announcement under `sequence` of the blob `blob_hash`, which stands at that version
    /// too.
    fn offer(sequence: u64, blob_hash: &str, sources: &[u8]) -> Offer {
        Offer {
            sequence,
            version: sequence,
            blob_hash: blob_hash.to_string(),
            size: 1_024,
            sources: sources.iter().map(|seed| provider(*seed)).collect(),
        }
    }

    fn seen(sequence: u64, blob_hash: &str) -> Seen {
        Seen {
            sequence,
            blob_hash: blob_hash.to_string(),
        }
    }

    /// The outcome of `fetch` reconciled for an announcer the listener vouches for.
    fn fetched(fetch: &Fetch) -> Outcome {
        Outcome::Fetched {
            floor: Some(seen(fetch.offer.sequence, &fetch.offer.blob_hash)),
        }
    }

    fn one(fetches: Vec<Fetch>) -> Fetch {
        let [fetch] = fetches.try_into().unwrap();
        fetch
    }

    #[test]
    fn a_member_lane_takes_only_an_announcement_newer_than_what_its_provider_sent() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::TeamBlob, 1);
        assert!(
            queue
                .offer(from, true, offer(2, "s2", &[1]), now)
                .is_empty()
        );
        let first = one(queue.start(now));
        assert_eq!(first.offer, offer(2, "s2", &[1]));
        // An older announcement, or another blob under the same sequence, changes nothing...
        assert!(
            queue
                .offer(from, true, offer(1, "s1", &[1]), now)
                .is_empty()
        );
        assert!(
            queue
                .offer(from, true, offer(2, "other", &[1]), now)
                .is_empty()
        );
        // ...while a newer one of another blob replaces the running fetch.
        assert_eq!(
            queue.offer(from, true, offer(3, "s3", &[1]), now),
            [first.ticket]
        );
        let second = one(queue.start(now));
        queue.finish(first.ticket, fetched(&first), now);
        assert!(
            queue.start(now).is_empty(),
            "a replaced fetch no longer counts"
        );
        queue.finish(second.ticket, fetched(&second), now);
        // A replay of the announcement fetched last is turned away.
        assert!(
            queue
                .offer(from, true, offer(3, "s3", &[2]), now)
                .is_empty()
        );
        assert!(queue.start(now).is_empty());
        assert_eq!(queue.next_due(), None);
    }

    #[test]
    fn a_provider_announcing_back_below_what_was_fetched_is_fetched_again() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::TeamBlob, 1);
        let at_version = |sequence, blob_hash, version| Offer {
            version,
            ..offer(sequence, blob_hash, &[1])
        };
        queue.offer(from, true, at_version(1, "v30", 30), now);
        let fetched_v30 = one(queue.start(now));
        queue.finish(fetched_v30.ticket, fetched(&fetched_v30), now);
        // The provider adopted another branch, whose blob stands at a lower version, and
        // announces it under its next sequence.
        queue.offer(from, true, at_version(2, "adopted v25", 25), now);
        assert_eq!(one(queue.start(now)).offer.blob_hash, "adopted v25");
    }

    #[test]
    fn a_newer_announcement_replaces_a_waiting_one_whatever_its_version() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::TeamBlob, 1);
        let at_version = |sequence, blob_hash, version| Offer {
            version,
            ..offer(sequence, blob_hash, &[1])
        };
        queue.offer(from, true, at_version(1, "dead v30", 30), now);
        let failed = one(queue.start(now));
        queue.finish(failed.ticket, Outcome::Failed { retry: true }, now);
        queue.offer(from, true, at_version(2, "recent v25", 25), now);
        assert_eq!(one(queue.start(now)).offer.blob_hash, "recent v25");
    }

    #[test]
    fn a_newer_announcement_of_the_blob_fetched_last_is_turned_away() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::Tombstone, 1);
        queue.offer(from, true, offer(5, "tombstone", &[1]), now);
        let fetch = one(queue.start(now));
        queue.finish(fetch.ticket, fetched(&fetch), now);
        // Announced again to every neighbor that connects, the tombstone is fetched no more...
        assert!(
            queue
                .offer(from, true, offer(6, "tombstone", &[1]), now)
                .is_empty()
        );
        assert!(queue.start(now).is_empty());
        // ...and an announcement of another blob that is not newer stays behind it...
        assert!(
            queue
                .offer(from, true, offer(6, "older", &[1]), now)
                .is_empty()
        );
        assert!(queue.start(now).is_empty());
        // ...while a newer one is fetched.
        queue.offer(from, true, offer(7, "newer", &[1]), now);
        assert_eq!(one(queue.start(now)).offer.blob_hash, "newer");
    }

    #[test]
    fn a_newer_announcement_of_the_blob_being_fetched_keeps_its_fetch() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::TeamBlob, 1);
        queue.offer(from, true, offer(1, "blob", &[1]), now);
        let running = one(queue.start(now));
        // Announced again under a newer sequence and from another neighbor, the blob keeps
        // its fetch and gains a source...
        assert!(
            queue
                .offer(from, true, offer(2, "blob", &[2]), now)
                .is_empty()
        );
        assert!(queue.start(now).is_empty());
        let (_, waiting) = &queue.members[&(MEMBER, Kind::TeamBlob)][0];
        assert_eq!(
            (waiting.offer.sequence, waiting.offer.sources.len()),
            (2, 2)
        );
        // ...and once fetched, it is not fetched twice.
        queue.finish(running.ticket, fetched(&running), now);
        assert!(
            queue
                .offer(from, true, offer(3, "blob", &[2]), now)
                .is_empty()
        );
        assert!(queue.start(now).is_empty());
    }

    #[test]
    fn sequences_compare_within_one_provider_only() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let first_device = origin(MEMBER, Kind::TeamBlob, 1);
        queue.offer(first_device, true, offer(10, "first device", &[1]), now);
        let fetch = one(queue.start(now));
        queue.finish(fetch.ticket, fetched(&fetch), now);
        // The second device of the member counts its own sequence, lower here: it is fetched
        // too.
        let second_device = origin(MEMBER, Kind::TeamBlob, 2);
        queue.offer(second_device, true, offer(3, "second device", &[2]), now);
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
    fn a_floor_needs_a_fetch_the_listener_vouches_for() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::TeamBlob, 1);
        // A fetch settled without a floor turns its blob away for a while, but leaves no
        // floor, so that the same announcement is let in again once that turn ends...
        queue.offer(from, true, offer(4, "s4", &[1]), now);
        let unvouched = one(queue.start(now));
        queue.finish(unvouched.ticket, Outcome::Fetched { floor: None }, now);
        let later = now + TEAM_BLOB_HORIZON + Duration::from_secs(1);
        queue.offer(from, true, offer(4, "s4", &[1]), later);
        let fetch = one(queue.start(later));
        // ...a failed reconciliation leaves none either, and the blob is fetched again...
        queue.finish(fetch.ticket, Outcome::Failed { retry: true }, later);
        let retry = one(queue.start(later + RETRY_CAP));
        assert_eq!(retry.offer.sequence, 4);
        // ...while a vouched fetch turns its replays away.
        queue.finish(retry.ticket, fetched(&retry), later);
        queue.offer(from, true, offer(4, "s4", &[1]), later);
        assert!(queue.start(later + RETRY_CAP).is_empty());
    }

    #[test]
    fn a_stored_blob_settles_what_its_provider_announced_before_it() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::TeamBlob, 1);
        queue.offer(from, true, offer(5, "s5", &[1]), now);
        let unreachable = one(queue.start(now));
        queue.finish(unreachable.ticket, Outcome::Failed { retry: true }, now);
        // The provider now announces the blob stored already: its earlier announcement is
        // tried no more...
        assert!(queue.settle_stored(from, seen(6, "stored"), now).is_empty());
        assert_eq!(queue.next_due(), None);
        // ...and its announcements up to that one are replays.
        queue.offer(from, true, offer(6, "s6", &[1]), now);
        assert!(queue.start(now).is_empty());
    }

    #[test]
    fn identities_nobody_knows_leave_no_floor_behind() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let unknown = origin(OTHER, Kind::TeamBlob, 1);
        assert!(
            queue
                .settle_stored(unknown, seen(6, "stored"), now)
                .is_empty()
        );
        queue.offer(unknown, false, offer(2, "junk", &[1]), now);
        let fetch = one(queue.start(now));
        queue.finish(fetch.ticket, Outcome::Fetched { floor: None }, now);
        assert!(queue.floors.is_empty());
    }

    #[test]
    fn an_unknown_identity_that_settles_a_stored_blob_leaves_no_floor() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let unknown = origin(OTHER, Kind::TeamBlob, 1);
        // A fresh key announces a bogus blob into the shared lane, then the stored one...
        queue.offer(unknown, false, offer(2, "bogus", &[1]), now);
        assert!(
            queue
                .settle_stored(unknown, seen(6, "stored"), now)
                .is_empty()
        );
        // ...which settles its waiting announcement without a floor to push others out.
        assert!(queue.shared.is_empty());
        assert!(queue.floors.is_empty());
    }

    #[test]
    fn a_reclassification_aborts_the_fetch_it_replaces_and_keeps_floors() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let admin = origin(OTHER, Kind::Tombstone, 1);
        queue.offer(admin, false, offer(4, "s4", &[1]), now);
        let running = one(queue.start(now));
        assert!(running.shared);
        // A newer announcement reaches the admin's own lane before the shared one moves there.
        queue.offer(admin, true, offer(5, "s5", &[1]), now);
        assert_eq!(
            queue.reclassify(|identity| *identity == OTHER, |_| false),
            [running.ticket]
        );
        assert!(queue.shared.is_empty());
        let fetch = one(queue.start(now));
        assert_eq!((fetch.offer.sequence, fetch.shared), (5, false));
        queue.finish(fetch.ticket, fetched(&fetch), now);
        // Once the admin leaves the stored copy, its floor still turns replays away.
        assert!(queue.reclassify(|_| false, |_| false).is_empty());
        queue.offer(admin, false, offer(5, "s5", &[1]), now);
        assert!(queue.start(now).is_empty());
    }

    #[test]
    fn new_sources_for_a_blob_waiting_to_be_retried_make_it_due_at_once() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::TeamBlob, 1);
        queue.offer(from, true, offer(2, "s2", &[1]), now);
        let failed = one(queue.start(now));
        queue.finish(failed.ticket, Outcome::Failed { retry: true }, now);
        assert!(queue.start(now).is_empty());
        assert!(queue.next_due() >= Some(now + RETRY_BASE));
        // The same blob relayed by more neighbors adds them, up to a bound.
        queue.offer(from, true, offer(2, "s2", &[1, 2, 3, 4, 5]), now);
        assert_eq!(one(queue.start(now)).offer, offer(2, "s2", &[1, 2, 3, 4]));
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
        queue.offer(from, true, offer(2, "s2", &[1]), now);
        let failed = one(queue.start(now));
        queue.finish(failed.ticket, Outcome::Failed { retry: false }, now);
        assert_eq!(queue.next_due(), None);
        queue.offer(from, true, offer(2, "s2", &[1]), now);
        assert_eq!(one(queue.start(now)).offer.sequence, 2);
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
        queue.raise_floor(member, seen(1, "blob"), now);
        // An identity announcing authentic blobs under many providers...
        for seed in 1..=10 {
            let later = now + Duration::from_millis(seed.into());
            queue.raise_floor(origin(OTHER, Kind::TeamBlob, seed), seen(1, "blob"), later);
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
        queue.offer(admin, false, offer(4, "s4", &[1]), now);
        let shared = one(queue.start(now));
        assert!(shared.shared);
        // Once the stored copy lists the admin, its fetch starts again in a place of the
        // members...
        assert_eq!(
            queue.reclassify(|identity| *identity == OTHER, |_| false),
            [shared.ticket]
        );
        let member = one(queue.start(now));
        assert_eq!((member.offer.sequence, member.shared), (4, false));
        // ...and back in the shared place once it no longer does.
        assert_eq!(queue.reclassify(|_| false, |_| false), [member.ticket]);
        assert!(one(queue.start(now)).shared);
    }

    #[test]
    fn a_finished_fetch_keeps_its_ticket_when_its_identity_changes_lanes() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let admin = origin(OTHER, Kind::Tombstone, 1);
        queue.offer(admin, false, offer(4, "s4", &[1]), now);
        let finished = one(queue.start(now));
        // Its task ended before the stored copy listed the admin: nothing starts again...
        let moved = queue.reclassify(
            |identity| *identity == OTHER,
            |ticket| *ticket == finished.ticket,
        );
        assert!(moved.is_empty());
        assert!(queue.start(now).is_empty());
        // ...and its outcome settles the announcement in its new lane.
        queue.finish(finished.ticket, fetched(&finished), now);
        assert!(queue.members[&(OTHER, Kind::Tombstone)].is_empty());
        assert_eq!(queue.next_due(), None);
    }

    #[test]
    fn tombstones_fetched_from_one_provider_are_not_fetched_again_in_turn() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::Tombstone, 1);
        // An admin removed the member twice within the retention, and its device serves both
        // tombstones...
        for (sequence, tombstone) in [(1, "first removal"), (2, "second removal")] {
            queue.offer(from, true, offer(sequence, tombstone, &[1]), now);
            let fetch = one(queue.start(now));
            queue.finish(fetch.ticket, fetched(&fetch), now);
        }
        // ...then announces both again whenever a neighbor connects, which fetches neither.
        for (sequence, tombstone) in [
            (3, "first removal"),
            (4, "second removal"),
            (5, "first removal"),
        ] {
            assert!(
                queue
                    .offer(from, true, offer(sequence, tombstone, &[1]), now)
                    .is_empty()
            );
            assert!(queue.start(now).is_empty(), "{tombstone} fetched again");
        }
    }

    #[test]
    fn a_tombstone_announced_again_keeps_its_horizon() {
        let mut queue = FetchQueue::default();
        let announced = Instant::now();
        let from = origin(MEMBER, Kind::Tombstone, 1);
        queue.offer(from, true, offer(1, "tombstone", &[1]), announced);
        let failed = one(queue.start(announced));
        queue.finish(failed.ticket, Outcome::Failed { retry: true }, announced);
        // Announced again ten days later...
        let later = announced + Duration::from_secs(10 * 24 * 60 * 60);
        queue.offer(from, true, offer(2, "tombstone", &[1]), later);
        // ...it still leaves its lane once its first announcement is past the retention of
        // its provider.
        let past = announced + super::super::blob_transfer::TOMBSTONE_RETENTION;
        let retry = one(queue.start(past));
        queue.finish(retry.ticket, Outcome::Failed { retry: true }, past);
        assert_eq!(queue.next_due(), None);
    }

    #[test]
    fn tombstones_failing_in_turn_keep_the_horizon_of_their_first_announcement() {
        let mut queue = FetchQueue::default();
        let first_seen = Instant::now();
        let from = origin(MEMBER, Kind::Tombstone, 1);
        let mut sequence = 0;
        let mut announce_and_fail = |queue: &mut FetchQueue, tombstone: &str, at: Instant| {
            sequence += 1;
            queue.offer(from, true, offer(sequence, tombstone, &[1]), at);
            let attempt = one(queue.start(at));
            queue.finish(attempt.ticket, Outcome::Failed { retry: true }, at);
        };
        // Two tombstones of one provider fail when first announced...
        announce_and_fail(&mut queue, "first removal", first_seen);
        announce_and_fail(&mut queue, "second removal", first_seen);
        // ...and again when announced in turn ten days later...
        let later = first_seen + Duration::from_secs(10 * 24 * 60 * 60);
        announce_and_fail(&mut queue, "first removal", later);
        announce_and_fail(&mut queue, "second removal", later);
        // ...yet the one waiting leaves its lane once the retention of its provider, counted
        // from when the lane first saw it, has passed.
        let past = first_seen + super::super::blob_transfer::TOMBSTONE_RETENTION;
        let retry = one(queue.start(past));
        queue.finish(retry.ticket, Outcome::Failed { retry: true }, past);
        assert_eq!(queue.next_due(), None);
    }

    #[test]
    fn a_flood_of_unknown_origins_keeps_the_horizon_of_a_member_tombstone() {
        let mut queue = FetchQueue::default();
        let first_seen = Instant::now();
        let admin = origin(MEMBER, Kind::Tombstone, 1);
        let fail = |queue: &mut FetchQueue, at: Instant| {
            let attempt = queue
                .start(at)
                .into_iter()
                .find(|fetch| fetch.ticket.origin == admin)
                .unwrap();
            queue.finish(attempt.ticket, Outcome::Failed { retry: true }, at);
        };
        // The tombstone of a member fails when first announced...
        queue.offer(admin, true, offer(1, "removal", &[1]), first_seen);
        fail(&mut queue, first_seen);
        // ...then more unknown identities than a listener remembers origins announce
        // tombstones for this device...
        for seed in 0..=FLOOR_CAPACITY {
            let mut identity = [9; 32];
            identity[..8].copy_from_slice(&(seed as u64).to_be_bytes());
            let stranger = Origin {
                identity,
                kind: Kind::Tombstone,
                provider: provider(2),
            };
            let at = first_seen + Duration::from_secs(1 + seed as u64);
            queue.offer(
                stranger,
                false,
                offer(1, &format!("forged {seed}"), &[2]),
                at,
            );
        }
        // ...and ten days later the member announces another tombstone, then the first one
        // again.
        let later = first_seen + Duration::from_secs(10 * 24 * 60 * 60);
        queue.offer(admin, true, offer(2, "another removal", &[1]), later);
        fail(&mut queue, later);
        queue.offer(admin, true, offer(3, "removal", &[1]), later);
        fail(&mut queue, later);
        // The first tombstone still leaves its lane once the retention counted from when it
        // was first seen has passed.
        let past = first_seen + super::super::blob_transfer::TOMBSTONE_RETENTION;
        fail(&mut queue, past);
        assert!(queue.members[&(MEMBER, Kind::Tombstone)].is_empty());
    }

    #[test]
    fn a_blob_turned_away_is_not_fetched_again_before_its_horizon() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::TeamBlob, 1);
        queue.offer(from, true, offer(1, "bogus", &[1]), now);
        let fetch = one(queue.start(now));
        queue.finish(fetch.ticket, Outcome::Fetched { floor: None }, now);
        // Announced again under a higher sequence, the blob fetched without a floor is
        // turned away...
        assert!(
            queue
                .offer(from, true, offer(2, "bogus", &[1]), now)
                .is_empty()
        );
        assert!(queue.start(now).is_empty());
        // ...until the horizon of its kind, and it never became a floor.
        let past = now + TEAM_BLOB_HORIZON + Duration::from_secs(1);
        queue.offer(from, true, offer(2, "bogus", &[1]), past);
        assert_eq!(one(queue.start(past)).offer, offer(2, "bogus", &[1]));
    }

    #[test]
    fn a_flood_of_unknown_blobs_turned_away_keeps_what_a_member_lane_turned_away() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let admin = origin(MEMBER, Kind::TeamBlob, 1);
        queue.offer(admin, true, offer(1, "bogus", &[1]), now);
        let fetch = one(queue.start(now));
        queue.finish(fetch.ticket, Outcome::Fetched { floor: None }, now);
        // More unknown identities than a listener remembers blobs turned away for have their
        // blobs turned away, each later than the member's, whose turn thus ends first...
        let mut at = now;
        for seed in 0..=FLOOR_CAPACITY {
            at += Duration::from_secs(1);
            let mut identity = [9; 32];
            identity[..8].copy_from_slice(&(seed as u64).to_be_bytes());
            let stranger = Origin {
                identity,
                kind: Kind::TeamBlob,
                provider: provider(2),
            };
            queue.offer(
                stranger,
                false,
                offer(1, &format!("forged {seed}"), &[2]),
                at,
            );
            let fetch = queue
                .start(at)
                .into_iter()
                .find(|fetch| fetch.ticket.origin == stranger)
                .unwrap();
            queue.finish(fetch.ticket, Outcome::Fetched { floor: None }, at);
        }
        // ...and the blob that the lane of the member turned away still is.
        assert!(
            queue
                .offer(admin, true, offer(2, "bogus", &[1]), at)
                .is_empty()
        );
        assert!(
            queue
                .start(at)
                .iter()
                .all(|fetch| fetch.ticket.origin != admin)
        );
    }

    #[test]
    fn a_blob_turned_away_is_fetched_again_once_the_stored_copy_changes() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let from = origin(MEMBER, Kind::TeamBlob, 1);
        queue.offer(from, true, offer(1, "undecryptable", &[1]), now);
        let fetch = one(queue.start(now));
        queue.finish(fetch.ticket, Outcome::Fetched { floor: None }, now);
        assert!(
            queue
                .offer(from, true, offer(2, "undecryptable", &[1]), now)
                .is_empty()
        );
        // A new stored copy may hold the key that the blob lacked...
        queue.reclassify(|_| true, |_| false);
        // ...so that the blob is fetched again.
        queue.offer(from, true, offer(3, "undecryptable", &[1]), now);
        assert_eq!(one(queue.start(now)).offer, offer(3, "undecryptable", &[1]));
    }

    #[test]
    fn a_blob_fetched_without_a_floor_is_not_fetched_again_under_a_fresh_key() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        // An identity the stored copy does not list announces an authentic blob, which
        // applies without a floor...
        let first_key = origin(OTHER, Kind::TeamBlob, 1);
        queue.offer(first_key, false, offer(1, "old blob", &[1]), now);
        let fetch = one(queue.start(now));
        queue.finish(fetch.ticket, Outcome::Fetched { floor: None }, now);
        // ...then announces it again under a fresh key.
        let fresh_key = origin([3; 32], Kind::TeamBlob, 1);
        queue.offer(fresh_key, false, offer(2, "old blob", &[1]), now);
        assert!(queue.start(now).is_empty());
    }

    #[test]
    fn a_waiting_announcement_of_a_blob_turned_away_is_never_fetched() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let first = origin(MEMBER, Kind::TeamBlob, 1);
        let second = origin(MEMBER, Kind::TeamBlob, 2);
        let busy = origin(OTHER, Kind::TeamBlob, 3);
        let stranger = origin([3; 32], Kind::TeamBlob, 4);
        // A provider of a member and an unknown identity each run a fetch...
        queue.offer(first, true, offer(1, "newer snapshot", &[1]), now);
        queue.offer(busy, false, offer(1, "other blob", &[3]), now);
        let running = queue.start(now);
        assert_eq!(running.len(), 2);
        // ...while another provider of the member and another unknown identity announce the
        // blob of the first fetch, and wait.
        queue.offer(second, true, offer(1, "newer snapshot", &[2]), now);
        queue.offer(stranger, false, offer(1, "newer snapshot", &[4]), now);
        assert!(queue.start(now).is_empty());
        // Once the first fetch ends without a floor, neither waiting announcement starts one.
        for fetch in running {
            let outcome = if fetch.ticket.origin == first {
                Outcome::Fetched { floor: None }
            } else {
                Outcome::Failed { retry: false }
            };
            queue.finish(fetch.ticket, outcome, now);
        }
        assert!(queue.start(now).is_empty());
        assert_eq!(queue.next_due(), None);
    }

    #[test]
    fn a_blob_stored_already_is_not_turned_away() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        queue.offer(
            origin(MEMBER, Kind::TeamBlob, 1),
            true,
            offer(1, "stored blob", &[1]),
            now,
        );
        let fetch = one(queue.start(now));
        queue.finish(fetch.ticket, Outcome::Stored, now);
        // Nothing keeps another provider from announcing it: the stored copy settles such
        // an announcement before any lane takes it.
        let second = origin(MEMBER, Kind::TeamBlob, 2);
        queue.offer(second, true, offer(2, "stored blob", &[2]), now);
        assert_eq!(one(queue.start(now)).offer, offer(2, "stored blob", &[2]));
    }

    #[test]
    fn a_misversioned_announcement_leaves_the_correct_one_waiting() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let stranger = origin(OTHER, Kind::TeamBlob, 1);
        let busy = origin(MEMBER, Kind::TeamBlob, 2);
        let admin = origin(MEMBER, Kind::TeamBlob, 3);
        // An unknown key names a blob that signs version 3 under version 9, while the lane of
        // the admin fetches another blob...
        let misversioned = Offer {
            version: 9,
            ..offer(1, "genuine", &[1])
        };
        queue.offer(stranger, false, misversioned, now);
        queue.offer(busy, true, offer(1, "other blob", &[2]), now);
        let running = queue.start(now);
        assert_eq!(running.len(), 2);
        // ...and announcements of that blob wait under the version it signs and under yet
        // another version.
        let correct = Offer {
            version: 3,
            ..offer(2, "genuine", &[3])
        };
        queue.offer(admin, true, correct, now);
        let second_stranger = origin([3; 32], Kind::TeamBlob, 4);
        let other_version = Offer {
            version: 8,
            ..offer(2, "genuine", &[4])
        };
        queue.offer(second_stranger, false, other_version, now);
        assert!(queue.start(now).is_empty());
        // The fetch of the unknown key finds the version the blob signs...
        for fetch in running {
            let outcome = if fetch.ticket.origin == stranger {
                Outcome::Misversioned { signed: 3 }
            } else {
                Outcome::Fetched {
                    floor: Some(seen(1, "other blob")),
                }
            };
            queue.finish(fetch.ticket, outcome, now);
        }
        // ...so that only the announcement under that version is fetched.
        let fetches = queue.start(now);
        assert_eq!(fetches.len(), 1);
        assert_eq!(fetches[0].ticket.origin, admin);
        assert_eq!(queue.next_due(), None);
    }

    #[test]
    fn a_misversioned_blob_is_fetched_once_whatever_versions_follow() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let stranger = origin(OTHER, Kind::TeamBlob, 1);
        let misversioned = Offer {
            version: 9,
            ..offer(1, "genuine", &[1])
        };
        queue.offer(stranger, false, misversioned, now);
        let fetch = one(queue.start(now));
        queue.finish(fetch.ticket, Outcome::Misversioned { signed: 3 }, now);
        // The same key cycles through other versions, which fetch nothing...
        for (sequence, version) in [(2, 10), (3, 11), (4, 12)] {
            let cycled = Offer {
                version,
                ..offer(sequence, "genuine", &[1])
            };
            queue.offer(stranger, false, cycled, now);
            assert!(queue.start(now).is_empty());
        }
        // ...while the version the blob signs is still fetched.
        let signed = Offer {
            version: 3,
            ..offer(5, "genuine", &[1])
        };
        queue.offer(stranger, false, signed, now);
        assert_eq!(one(queue.start(now)).offer.version, 3);
    }

    #[test]
    fn a_blob_turned_away_as_one_kind_is_still_fetched_as_the_other() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        let team_blob = origin(OTHER, Kind::TeamBlob, 1);
        queue.offer(team_blob, false, offer(1, "blob", &[1]), now);
        let fetch = one(queue.start(now));
        queue.finish(fetch.ticket, Outcome::Fetched { floor: None }, now);
        let tombstone = origin(OTHER, Kind::Tombstone, 1);
        queue.offer(tombstone, false, offer(2, "blob", &[1]), now);
        assert_eq!(one(queue.start(now)).ticket.origin, tombstone);
    }
    #[test]
    fn promoting_known_tombstones_respects_the_member_history_limit() {
        let mut queue = FetchQueue::default();
        let now = Instant::now();
        for seed in 0..PROVIDERS_PER_LANE as u8 {
            let member = origin(MEMBER, Kind::Tombstone, seed);
            queue.offer(member, true, offer(1, "known", &[seed]), now);
        }
        let promoted = origin(MEMBER, Kind::Tombstone, 42);
        queue.offer(promoted, false, offer(1, "new", &[42]), now);
        let later = now + Duration::from_secs(30);
        queue.offer(promoted, true, offer(2, "new", &[42]), later);
        assert_eq!(queue.first_seen.len(), PROVIDERS_PER_LANE);
        assert_eq!(queue.horizon_start(promoted,true,"new",later),now);
        assert!(!queue.shared_first_seen.contains_key(&promoted));
    }
}
