use super::*;

#[test]
fn a_failed_fetch_waits_twice_as_long_each_time_up_to_a_cap() {
    for (failures, min_ms, max_ms) in [
        (1, 1000, 1250),
        (2, 2000, 2500),
        (3, 4000, 5000),
        (8, 128000, 160000),
        (9, 256000, 300000),
        (10, 300000, 300000),
        (u32::MAX, 300000, 300000),
    ] {
        let delay = waiting::backoff(failures);
        let expected = Duration::from_millis(min_ms)..=Duration::from_millis(max_ms);
        assert!(
            expected.contains(&delay),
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
