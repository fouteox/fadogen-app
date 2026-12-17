use super::*;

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
    let past = announced + crate::domain::teams::sync::blob_transfer::TOMBSTONE_RETENTION;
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
    let past = first_seen + crate::domain::teams::sync::blob_transfer::TOMBSTONE_RETENTION;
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
    let past = first_seen + crate::domain::teams::sync::blob_transfer::TOMBSTONE_RETENTION;
    fail(&mut queue, past);
    assert!(queue.members[&(MEMBER, Kind::Tombstone)].is_empty());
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
    queue.reclassify(|id| *id == MEMBER, |_| false);
    let later = now + Duration::from_secs(30);
    queue.offer(promoted, true, offer(2, "new", &[42]), later);
    assert_eq!(queue.first_seen.len(), PROVIDERS_PER_LANE);
    assert_eq!(queue.horizon_start(promoted, true, "new", later), now);
    assert!(!queue.shared_first_seen.contains_key(&promoted));
}
