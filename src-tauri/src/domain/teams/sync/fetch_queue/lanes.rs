use super::*;

impl FetchQueue {
    /// Moves announcements between lanes once the members of the stored copy change. Those
    /// of an identity that is no longer a member move to the shared lane, and those of an
    /// identity that became one move to its own lanes. A fetch still running for a moved
    /// announcement starts again, in a place of its new sort, while one that `finished`
    /// already keeps its ticket, so that its outcome settles the announcement where it
    /// moved. Floors stay, while the blobs turned away are forgotten, since the new copy may
    /// take them up differently, as when a received rotation brings the key one lacked.
    /// Returns the tickets of the running fetches that moved, were replaced or were pushed
    /// out, which the caller aborts.
    pub(in crate::domain::teams::sync) fn reclassify(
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

/// Pushes out of `lane` its least recently announced entry, preferring one that no fetch
/// runs for. Returns its key and the id of the fetch it cancels, if one ran.
pub(super) fn push_out<K>(lane: &mut Vec<(K, Waiting)>) -> Option<(K, u64)> {
    let oldest = lane
        .iter()
        .enumerate()
        .min_by_key(|(_, (_, held))| (held.running.is_some(), held.touched))
        .map(|(position, _)| position)?;
    let (key, held) = lane.swap_remove(oldest);
    held.running.map(|id| (key, id))
}

/// The most overdue announcement of `lane` by `now`, unless a fetch runs for one of them.
pub(super) fn most_overdue<K>(
    lane: &mut [(K, Waiting)],
    now: Instant,
) -> Option<(&K, &mut Waiting)> {
    if lane.iter().any(|(_, held)| held.running.is_some()) {
        return None;
    }
    lane.iter_mut()
        .filter(|(_, held)| held.due <= now)
        .min_by_key(|(_, held)| held.due)
        .map(|(key, held)| (&*key, held))
}

/// When the earliest announcement of `lane` falls due, unless a fetch runs for one of them.
pub(super) fn earliest<K>(lane: &[(K, Waiting)]) -> Option<Instant> {
    if lane.iter().any(|(_, held)| held.running.is_some()) {
        return None;
    }
    lane.iter().map(|(_, held)| held.due).min()
}

/// Marks `waiting` as fetched under a new ticket, and returns that fetch.
pub(super) fn begin(
    last_id: &mut u64,
    origin: Origin,
    shared: bool,
    waiting: &mut Waiting,
) -> Fetch {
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
