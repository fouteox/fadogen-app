use super::*;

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
