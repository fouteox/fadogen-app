use super::*;

/// Builds a snapshot carrying a tall history: `n` sequential single-field
/// mutations atop the base payload. Each `apply_onto` runs under a fresh random
/// peer id, so the changes never coalesce, the history grows by ~one change
/// (one op) per mutation, enough to drive real shallow compaction.
fn tall_history(n: usize) -> Vec<u8> {
    let mut snap = snapshot_from_payload(&payload()).unwrap();
    for i in 0..n {
        let mut p = hydrate(&snap).unwrap();
        p.name = format!("rename-{i}");
        snap = apply_onto(&snap, &p).unwrap();
    }
    snap
}

/// Compaction is a LOSSLESS re-encoding of the current view: with enough
/// history it yields a shallow snapshot, yet every field, including the
/// rotation generation and per-credential `rotated_generation`, survives.
#[test]
fn compaction_preserves_the_full_current_view() {
    let mut p = payload();
    p.rotation_generation = 3;
    p.integrations[0].rotated_generation = 2;
    p.servers[0].rotated_generation = 1;
    let mut snap = snapshot_from_payload(&p).unwrap();
    for i in 0..400 {
        let mut cur = hydrate(&snap).unwrap();
        cur.description = Some(format!("edit-{i}"));
        snap = apply_onto(&snap, &cur).unwrap();
    }
    assert!(!is_shallow(&snap).unwrap(), "the source is a full snapshot");

    let shallow = compact(&snap).unwrap();
    assert!(
        is_shallow(&shallow).unwrap(),
        "enough history → compaction drops to a shallow snapshot"
    );

    let before = hydrate(&snap).unwrap();
    let after = hydrate(&shallow).unwrap();
    assert_eq!(after.rotation_generation, 3);
    assert_eq!(after.servers, before.servers);
    assert_eq!(after.integrations, before.integrations);
    assert_eq!(after.members, before.members);
    assert_eq!(after.description, before.description);
    assert_eq!(after.servers[0].rotated_generation, 1);
    assert_eq!(after.integrations[0].rotated_generation, 2);
}

/// A compacted snapshot reports the SAME version vector as its source, so an
/// up-to-date peer reads it as `Equal` (keeps its copy). Compaction never
/// looks like a regression or a new version to a caught-up peer; it propagates
/// only when this peer's next mutation builds on the shallow base.
#[test]
fn compacted_is_causally_equal_to_its_source() {
    let snap = tall_history(400);
    let shallow = compact(&snap).unwrap();
    assert!(is_shallow(&shallow).unwrap());
    assert_eq!(compare(&snap, &shallow).unwrap(), Causality::Equal);
    assert_eq!(compare(&shallow, &snap).unwrap(), Causality::Equal);
}

/// Compaction BOUNDS growth: a long history collapses to roughly the retention
/// window while the read view is preserved.
#[test]
fn compaction_bounds_history_growth() {
    let snap = tall_history(400);
    let grown = history_len(&snap).unwrap();
    assert!(
        grown >= 400,
        "history accrues ~one change per mutation (got {grown})"
    );

    let shallow = compact(&snap).unwrap();
    let kept = history_len(&shallow).unwrap();
    assert!(
        kept < grown,
        "compaction drops old history ({kept} < {grown})"
    );
    assert!(
        kept + 100 <= grown,
        "it drops meaningfully more than the window slack ({kept} + 100 vs {grown})"
    );
    assert_eq!(
        hydrate(&shallow).unwrap().name,
        "rename-399",
        "the current view is intact"
    );
}

/// `apply_onto` works on a SHALLOW base and the result stays bounded: mutating
/// a compacted snapshot appends onto the shallow root rather than resurrecting
/// the dropped history.
#[test]
fn apply_onto_a_shallow_base_stays_bounded() {
    let shallow = compact(&tall_history(400)).unwrap();
    assert!(is_shallow(&shallow).unwrap());
    let kept = history_len(&shallow).unwrap();

    let mut p = hydrate(&shallow).unwrap();
    p.servers.push(server("s2", "Server 2"));
    let next = apply_onto(&shallow, &p).unwrap();

    assert_eq!(hydrate(&next).unwrap().servers.len(), 2);
    assert!(
        is_shallow(&next).unwrap(),
        "the shallow root carries forward"
    );
    assert!(
        history_len(&next).unwrap() <= kept + 3,
        "one mutation atop the shallow root, not a resurrected history"
    );
}

/// `compact_if_oversized` is a no-op below the threshold (a short history is
/// left as a full snapshot) and compacts above it.
#[test]
fn compact_if_oversized_respects_the_threshold() {
    let small = snapshot_from_payload(&payload()).unwrap();
    let untouched = compact_if_oversized(&small).unwrap();
    assert!(
        !is_shallow(&untouched).unwrap(),
        "a small history is left uncompacted"
    );
    assert_eq!(untouched, small, "and returned byte-identical");

    let big = tall_history(COMPACTION_TRIGGER_CHANGES + 50);
    let compacted = compact_if_oversized(&big).unwrap();
    assert!(
        is_shallow(&compacted).unwrap(),
        "a history past the threshold is compacted"
    );
    assert_eq!(
        hydrate(&compacted).unwrap().name,
        hydrate(&big).unwrap().name
    );
}

/// A peer whose un-synced edit branched WITHIN the retained window still merges
/// cleanly into a compacted snapshot, the common case (a recently-synced
/// admin's concurrent edit). It must never fall back to re-onboard.
#[test]
fn merge_of_a_branch_within_the_window_is_complete() {
    let shared = tall_history(400);

    // Local compacts; its shallow root sits ~one window below the head.
    let local = compact(&shared).unwrap();
    assert!(is_shallow(&local).unwrap());

    // Both peers branch from the shared head (inside the window) and edit
    // concurrently.
    let mut lp = hydrate(&local).unwrap();
    lp.name = "local-edit".to_string();
    let local2 = apply_onto(&local, &lp).unwrap();

    let mut rp = hydrate(&shared).unwrap();
    rp.servers.push(server("remote-srv", "Remote"));
    let remote = apply_onto(&shared, &rp).unwrap();

    assert_eq!(compare(&local2, &remote).unwrap(), Causality::Concurrent);

    let merged = merge(&local2, &remote)
        .unwrap()
        .snapshot()
        .expect("a branch at the shared head is within the window → mergeable");
    let mp = hydrate(&merged).unwrap();
    assert_eq!(mp.name, "local-edit");
    assert!(mp.servers.iter().any(|s| s.id == "remote-srv"));
}

/// Regression (adversarial review): a single BULK commit far wider than the
/// window must NOT collapse the shallow root onto the head. Because the window
/// is counted in CHANGES, not Lamport ops, one fat commit is just one change, so
/// a peer that branched one change below it stays mergeable instead of being
/// wrongly forced onto the lossy re-onboard path.
#[test]
fn a_bulk_head_change_does_not_collapse_the_window() {
    let shared = tall_history(400);

    // One bulk mutation as the HEAD change: 15 servers (~28 leaves each) added
    // in a SINGLE apply_onto, hundreds of ops, but ONE change.
    let mut bulk = hydrate(&shared).unwrap();
    for i in 0..15 {
        bulk.servers.push(server(&format!("bulk-{i}"), "Bulk"));
    }
    let with_bulk = apply_onto(&shared, &bulk).unwrap();
    let shallow = compact(&with_bulk).unwrap();
    assert!(is_shallow(&shallow).unwrap());

    // A peer that branched at `shared`, one change below the bulk head, well
    // within the change window, still merges cleanly.
    let mut rp = hydrate(&shared).unwrap();
    rp.servers.push(server("recent-remote", "Recent"));
    let remote = apply_onto(&shared, &rp).unwrap();
    assert!(
        matches!(merge(&shallow, &remote).unwrap(), MergeOutcome::Merged(_)),
        "a peer one change below a fat head commit must remain mergeable"
    );
}

/// A peer staler than the retention window, its edit branched BELOW the
/// shallow root, can no longer be merged: Loro parks its ops as pending, so
/// `merge` reports `Incomplete` instead of silently dropping them. This is the
/// signal that drives the listener's re-onboard fallback.
#[test]
fn merge_of_a_branch_below_the_window_is_incomplete() {
    // A long-offline peer that branched early and edited there.
    let early = snapshot_from_payload(&payload()).unwrap();
    let mut stale_p = hydrate(&early).unwrap();
    stale_p.servers.push(server("stale-srv", "Stale"));
    let stale = apply_onto(&early, &stale_p).unwrap();

    // Meanwhile the team advanced far past `early` and compacted, dropping the
    // history the stale edit is concurrent with.
    let mut advanced = early.clone();
    for i in 0..400 {
        let mut p = hydrate(&advanced).unwrap();
        p.description = Some(format!("edit-{i}"));
        advanced = apply_onto(&advanced, &p).unwrap();
    }
    let compacted = compact(&advanced).unwrap();
    assert!(is_shallow(&compacted).unwrap());

    assert_eq!(
        compare(&compacted, &stale).unwrap(),
        Causality::Concurrent,
        "the stale edit is genuinely concurrent with the dropped history"
    );
    assert!(
        matches!(merge(&compacted, &stale).unwrap(), MergeOutcome::Incomplete),
        "below the shallow root → not mergeable, the caller must re-onboard"
    );
}
