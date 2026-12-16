use super::*;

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
