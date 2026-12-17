use super::*;

/// RED-first convergence guarantee: two admins concurrently add DIFFERENT
/// servers from a common base; after exchanging snapshots both adds survive
/// and both replicas hold identical state. This is the cross-peer lost-update
/// the migration exists to fix.
#[test]
fn concurrent_different_adds_are_not_lost() {
    let base = snapshot_from_payload(&payload()).unwrap();

    // Admin A adds s_a; admin B adds s_b, independently, from `base`.
    let mut ta = hydrate(&base).unwrap();
    ta.servers.push(server("s_a", "From A"));
    let snap_a = apply_onto(&base, &ta).unwrap();

    let mut tb = hydrate(&base).unwrap();
    tb.servers.push(server("s_b", "From B"));
    let snap_b = apply_onto(&base, &tb).unwrap();

    assert_eq!(
        compare(&snap_a, &snap_b).unwrap(),
        Causality::Concurrent,
        "the two edits must be genuinely concurrent"
    );

    // Each side merges the other; both converge with no lost add.
    let merged_a = merge_complete(&snap_a, &snap_b);
    let merged_b = merge_complete(&snap_b, &snap_a);

    let pa = hydrate(&merged_a).unwrap();
    let pb = hydrate(&merged_b).unwrap();

    let ids: std::collections::HashSet<&str> = pa.servers.iter().map(|s| s.id.as_str()).collect();
    assert!(ids.contains("s1") && ids.contains("s_a") && ids.contains("s_b"));
    assert_eq!(
        pa.servers, pb.servers,
        "both replicas must converge identically"
    );
}

/// Two admins deposit tokens for different zones of the same server from a
/// common base: both credentials survive the merge, on both replicas.
#[test]
fn concurrent_dns01_credentials_on_one_server_both_survive() {
    let base = snapshot_from_payload(&payload()).unwrap();

    let mut ta = hydrate(&base).unwrap();
    ta.servers[0].dns_providers.push(dns01("example.org"));
    let snap_a = apply_onto(&base, &ta).unwrap();
    let mut tb = hydrate(&base).unwrap();
    tb.servers[0].dns_providers.push(dns01("example.net"));
    let snap_b = apply_onto(&base, &tb).unwrap();
    assert_eq!(compare(&snap_a, &snap_b).unwrap(), Causality::Concurrent);

    let pa = hydrate(&merge_complete(&snap_a, &snap_b)).unwrap();
    let pb = hydrate(&merge_complete(&snap_b, &snap_a)).unwrap();
    assert_eq!(
        pa.servers[0].dns_providers,
        vec![
            dns01("example.com"),
            dns01("example.net"),
            dns01("example.org")
        ]
    );
    assert_eq!(pa.servers, pb.servers, "both replicas converge identically");
}

/// A payload hydrated before a credential was recorded never drops it, and
/// a removed server takes its own credentials with it.
#[test]
fn a_stale_payload_keeps_a_credential_and_a_removed_server_drops_its_own() {
    let base = snapshot_from_payload(&payload()).unwrap();
    let mut stale = hydrate(&base).unwrap();
    stale.servers[0].dns_providers.clear();
    stale.servers[0].name = "Renamed".into();
    let kept = apply_onto(&base, &stale).unwrap();
    assert_eq!(
        hydrate(&kept).unwrap().servers[0].dns_providers,
        vec![dns01("example.com")]
    );

    let mut removed = hydrate(&kept).unwrap();
    let server = removed.servers.remove(0);
    let without = apply_onto(&kept, &removed).unwrap();
    let mut again = hydrate(&without).unwrap();
    again.servers.push(Server {
        dns_providers: vec![],
        ..server
    });
    let readded = hydrate(&apply_onto(&without, &again).unwrap()).unwrap();
    assert_eq!(readded.servers[0].dns_providers, vec![]);
}

/// Concurrent edits to DIFFERENT scalar fields of the SAME server both
/// survive the merge (per-field LWW), e.g. a rename racing a status change.
#[test]
fn concurrent_different_fields_same_record_both_survive() {
    let base = snapshot_from_payload(&payload()).unwrap();

    let mut ta = hydrate(&base).unwrap();
    ta.servers[0].name = "Renamed".to_string();
    let snap_a = apply_onto(&base, &ta).unwrap();

    let mut tb = hydrate(&base).unwrap();
    tb.servers[0].status = ServerStatus::Failed;
    let snap_b = apply_onto(&base, &tb).unwrap();

    let merged = hydrate(&merge_complete(&snap_a, &snap_b)).unwrap();
    assert_eq!(merged.servers[0].name, "Renamed");
    assert_eq!(merged.servers[0].status, ServerStatus::Failed);
}

/// Import is idempotent: re-merging an already-contained snapshot is a no-op
/// in causal terms (termination, no version oscillation).
#[test]
fn merge_is_idempotent_and_ordered() {
    let base = snapshot_from_payload(&payload()).unwrap();
    let mut t = hydrate(&base).unwrap();
    t.servers.push(server("s2", "S2"));
    let newer = apply_onto(&base, &t).unwrap();

    assert_eq!(compare(&newer, &base).unwrap(), Causality::RemoteContained);
    assert_eq!(compare(&base, &newer).unwrap(), Causality::RemoteNewer);
    assert_eq!(compare(&newer, &newer).unwrap(), Causality::Equal);

    // Merging an older snapshot into a newer one changes nothing.
    let remerged = merge_complete(&newer, &base);
    assert_eq!(compare(&newer, &remerged).unwrap(), Causality::Equal);
}

/// Concurrent delete on one side vs. edit on the other converges
/// deterministically (no panic, no divergence).
#[test]
fn concurrent_delete_vs_edit_converges() {
    let base = snapshot_from_payload(&payload()).unwrap();

    let mut ta = hydrate(&base).unwrap();
    ta.servers.clear(); // delete s1
    let snap_a = apply_onto(&base, &ta).unwrap();

    let mut tb = hydrate(&base).unwrap();
    tb.servers[0].name = "Edited".to_string();
    let snap_b = apply_onto(&base, &tb).unwrap();

    let pa = hydrate(&merge_complete(&snap_a, &snap_b)).unwrap();
    let pb = hydrate(&merge_complete(&snap_b, &snap_a)).unwrap();
    assert_eq!(pa.servers, pb.servers, "delete-vs-edit must converge");
}
