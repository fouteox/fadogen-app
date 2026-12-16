use super::*;

/// Headline scenario S1, end-to-end at the CRDT layer: admin A's removal
/// advances the generation on one branch; offline admin B adds an unprovisioned
/// server X on a concurrent branch. The merge keeps X and the advanced
/// generation, so X arrives exposed and the reconcile rotates its keys.
#[test]
fn s1_concurrent_server_add_during_removal_is_rotated_on_merge() {
    use crate::domain::teams::crdt::Causality;
    let base = crdt::snapshot_from_payload(&payload(vec![])).unwrap();

    let mut pa = crdt::hydrate(&base).unwrap();
    TeamService::record_member_removal(&mut pa).unwrap();
    let snap_a = crdt::apply_onto(&base, &pa).unwrap();

    let mut pb = crdt::hydrate(&base).unwrap();
    pb.servers.push(server("X", false, 0));
    let exposed_key = pb.servers[0].admin_private_key.clone();
    let snap_b = crdt::apply_onto(&base, &pb).unwrap();

    assert_eq!(
        crdt::compare(&snap_a, &snap_b).unwrap(),
        Causality::Concurrent
    );

    let merged = crdt::merge(&snap_a, &snap_b).unwrap().snapshot().unwrap();
    let mut mp = crdt::hydrate(&merged).unwrap();
    assert_eq!(
        mp.rotation_generation, 1,
        "the removal's generation survives the merge"
    );
    assert!(
        mp.servers[0].is_exposed(1),
        "X arrives exposed (born gen 0 < gen 1)"
    );

    TeamService::regenerate_exposed_unprovisioned_servers(&mut mp).unwrap();
    assert!(!mp.servers[0].is_exposed(1));
    assert!(
        mp.servers[0].admin_private_key != exposed_key,
        "X's exposed key is rotated by the merge-time reconcile"
    );
}

/// Two CONCURRENT removals each regenerate an unprovisioned server's keys; the
/// generation counter accumulates to 2 on merge, so the server, rotated at
/// generation 1, re-exposes and a fresh key (one neither concurrent removal
/// produced) is minted, cutting off a member removed by the *other* removal.
/// [scenario #7]
#[test]
fn s7_concurrent_unprovisioned_regen_re_exposes_on_merge() {
    let mut basep = payload(vec![]);
    basep.servers.push(server("X", false, 0));
    let base = crdt::snapshot_from_payload(&basep).unwrap();

    let mut pa = crdt::hydrate(&base).unwrap();
    TeamService::record_member_removal(&mut pa).unwrap();
    let snap_a = crdt::apply_onto(&base, &pa).unwrap();
    let key_a = crdt::hydrate(&snap_a).unwrap().servers[0]
        .admin_private_key
        .clone();

    let mut pb = crdt::hydrate(&base).unwrap();
    TeamService::record_member_removal(&mut pb).unwrap();
    let snap_b = crdt::apply_onto(&base, &pb).unwrap();

    let merged = crdt::merge(&snap_a, &snap_b).unwrap().snapshot().unwrap();
    let mut mp = crdt::hydrate(&merged).unwrap();
    assert_eq!(
        mp.rotation_generation, 2,
        "two concurrent removals accumulate to generation 2"
    );
    assert!(
        mp.servers[0].is_exposed(2),
        "the server rotated at gen 1 re-exposes at gen 2"
    );

    TeamService::regenerate_exposed_unprovisioned_servers(&mut mp).unwrap();
    assert!(!mp.servers[0].is_exposed(2));
    assert!(
        mp.servers[0].admin_private_key != key_a,
        "a fresh key is minted on merge, not one a removed member synced"
    );
}

/// A concurrent acknowledge cannot defeat a concurrent NEW removal: branch A
/// settles a token to the current generation while branch B's removal advances
/// it; the merge accumulates, leaving the token behind (exposed) again.
/// [scenario #3]
#[test]
fn s3_concurrent_acknowledge_does_not_defeat_a_new_removal() {
    let mut basep = payload(vec![integration("tok", 0)]);
    basep.rotation_generation = 1;
    let base = crdt::snapshot_from_payload(&basep).unwrap();

    // A: acknowledge → token caught up to gen 1.
    let mut pa = crdt::hydrate(&base).unwrap();
    pa.integrations[0].rotated_generation = pa.rotation_generation;
    let snap_a = crdt::apply_onto(&base, &pa).unwrap();

    // B (concurrent): a new removal → gen 2.
    let mut pb = crdt::hydrate(&base).unwrap();
    TeamService::record_member_removal(&mut pb).unwrap();
    let snap_b = crdt::apply_onto(&base, &pb).unwrap();

    let merged =
        crdt::hydrate(&crdt::merge(&snap_a, &snap_b).unwrap().snapshot().unwrap()).unwrap();
    assert_eq!(merged.rotation_generation, 2);
    assert!(
        merged.integrations[0].is_exposed(2),
        "the token re-exposes despite the concurrent acknowledge"
    );
}
