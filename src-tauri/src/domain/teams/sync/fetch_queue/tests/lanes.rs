use super::*;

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
