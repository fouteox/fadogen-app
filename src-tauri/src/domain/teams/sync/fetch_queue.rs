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

mod history;
mod lanes;
mod waiting;
use lanes::{begin, earliest, most_overdue, push_out};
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
}
/// The ticket of the fetch `id` of `origin`, if one ran.
fn tickets(origin: Origin, id: Option<u64>) -> Vec<Ticket> {
    id.map(|id| Ticket { origin, id }).into_iter().collect()
}

#[cfg(test)]
mod tests;
