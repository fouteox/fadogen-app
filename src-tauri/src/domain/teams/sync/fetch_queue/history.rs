use super::*;

impl FetchQueue {
    /// When the horizon of the blob `blob_hash` that `origin` announces starts: now for a team
    /// blob, and for a tombstone when a lane first saw its announcement. A listener remembers
    /// the last tombstones of as many origins per identity as a lane keeps providers, and of
    /// `FLOOR_CAPACITY` origins in all for identities that are a `member`, but of
    /// `SHARED_CAPACITY` origins apart for every other identity, forgetting the least
    /// recently used first. A record kept apart joins those of members once its identity is
    /// one, and the record of a former member stays among them.
    pub(super) fn horizon_start(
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

        let first = match record.tombstones.iter().find(|(held, _)| held == blob_hash) {
            Some((_, seen)) => *seen,
            None => {
                record.tombstones.push_back((blob_hash.to_string(), now));
                if record.tombstones.len() > PROVIDERS_PER_LANE {
                    record.tombstones.pop_front();
                }
                now
            }
        };
        // Promotion from shared history can add an origin even for a known digest.
        bound_history(records, origin, capacity, |record| record.used);
        first
    }
    /// Whether the announcement `offer` of `kind` is turned away past `now`: its blob is
    /// turned away as that kind, under any version or under every version but the signed one.
    pub(super) fn turns_away(&self, offer: &Offer, kind: Kind, now: Instant) -> bool {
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
    pub(super) fn turn_away(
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

    /// Raises the floor of `origin` to the sequence of `seen` when higher, and adds its blob
    /// to the last ones the floor names. A listener remembers as many floors per identity and
    /// kind as a lane keeps providers, and `FLOOR_CAPACITY` in all, forgetting the least
    /// recently used first.
    pub(super) fn raise_floor(&mut self, origin: Origin, seen: Seen, now: Instant) {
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

        bound_history(&mut self.floors, origin, FLOOR_CAPACITY, |floor| floor.used);
    }
}

fn bound_history<V>(
    records: &mut HashMap<Origin, V>,
    origin: Origin,
    capacity: usize,
    used: impl Fn(&V) -> Instant,
) {
    let same_lane = |held: &Origin| held.identity == origin.identity && held.kind == origin.kind;
    if records.keys().filter(|held| same_lane(held)).count() > PROVIDERS_PER_LANE {
        forget_least_recent(records, origin, same_lane, &used);
    }
    if records.len() > capacity {
        forget_least_recent(records, origin, |_| true, &used);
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
