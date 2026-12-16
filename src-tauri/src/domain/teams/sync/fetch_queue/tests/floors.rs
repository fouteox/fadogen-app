use super::*;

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
