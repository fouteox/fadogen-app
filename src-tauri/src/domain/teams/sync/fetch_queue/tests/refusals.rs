use super::*;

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
