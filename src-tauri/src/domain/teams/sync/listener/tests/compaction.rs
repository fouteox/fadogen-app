use super::*;

// =========================================================================
// SHALLOW-COMPACTION ADOPT-FALLBACK
// =========================================================================

/// The deterministic winner of an unmergeable (shallow-gap) divergence prefers
/// the side with MORE member removals (higher rotation generation), so
/// re-onboarding never silently un-revokes a removed member by adopting a
/// lower-generation blob. It is symmetric: both peers pick the same winner.
#[test]
fn unmergeable_winner_prefers_higher_generation_and_is_symmetric() {
    let mut low = decrypted(5, &[SELF_PK]);
    low.payload.rotation_generation = 1;
    low.snapshot = b"aaaa".to_vec();
    let mut high = decrypted(5, &[SELF_PK]);
    high.payload.rotation_generation = 2;
    high.snapshot = b"bbbb".to_vec();

    assert!(unmergeable_winner_is_remote(&low, &high));
    assert!(!unmergeable_winner_is_remote(&high, &low));
}

/// With equal generation and version, the winner falls back to the snapshot
/// hash, still deterministic and symmetric, so two peers converge on the same
/// winner and never oscillate.
#[test]
fn unmergeable_winner_breaks_ties_symmetrically() {
    let mut a = decrypted(5, &[SELF_PK]);
    a.payload.rotation_generation = 3;
    a.snapshot = b"alpha".to_vec();
    let mut b = decrypted(5, &[SELF_PK]);
    b.payload.rotation_generation = 3;
    b.snapshot = b"beta".to_vec();

    assert_ne!(
        unmergeable_winner_is_remote(&a, &b),
        unmergeable_winner_is_remote(&b, &a),
        "exactly one side wins, and both peers agree: no oscillation"
    );
}

/// When compaction has dropped the history a divergent remote depends on,
/// `build_merged_blob` returns `None` (refusing a lossy merge), so the admin
/// path re-onboards onto a deterministic winner instead of signing a blob
/// silently missing the remote's ops.
#[test]
fn build_merged_blob_reports_a_shallow_gap_as_unmergeable() {
    use crate::domain::teams::crdt;

    let member_secret = crypto::test_helpers::generate_secret_key();
    let member_pk = crypto::test_helpers::get_public_key(&member_secret);
    let admin = TeamMember {
        public_key: member_pk,
        name: "a".to_string(),
        role: TeamRole::Admin,
        added_at: "2025-01-01T00:00:00Z".to_string(),
        signing_identity: String::new(),
    };
    let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
    let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);

    let base_payload = TeamPayload {
        deployment_sites: vec![],
        site_secret_emissions: vec![],
        site_secret_incidents: vec![],
        retired_integrations: vec![],
        name: "T".to_string(),
        description: None,
        topic_id: None,
        integrations: vec![],
        servers: vec![],
        members: vec![admin],
        rotation_generation: 0,
    };
    let early = crdt::snapshot_from_payload(&base_payload).unwrap();

    // Stale remote: branched at `early` and edited there.
    let mut stale_payload = crdt::hydrate(&early).unwrap();
    stale_payload.name = "stale-edit".to_string();
    let stale_snap = crdt::apply_onto(&early, &stale_payload).unwrap();

    // Local advanced far past `early` and compacted, dropping the stale
    // branch's dependency history.
    let mut advanced = early.clone();
    for i in 0..400 {
        let mut p = crdt::hydrate(&advanced).unwrap();
        p.description = Some(format!("e{i}"));
        advanced = crdt::apply_onto(&advanced, &p).unwrap();
    }
    let local_snap = crdt::compact(&advanced).unwrap();
    assert!(crdt::is_shallow(&local_snap).unwrap());

    let control_log = control::test_support::control_log(&base_payload.members, &vk_b64);
    let anchor = control::test_support::genesis_hash(&control_log);
    let make_blob = |snap: &[u8], v: u64| {
        envelope::create_team_blob(
            &base_payload.members,
            snap,
            &auth(&signing_key, &control_log, v),
        )
        .unwrap()
    };
    let local_dt =
        envelope::decrypt_team_blob(&make_blob(&local_snap, 5), &member_secret, &anchor).unwrap();
    let stale_dt =
        envelope::decrypt_team_blob(&make_blob(&stale_snap, 2), &member_secret, &anchor).unwrap();

    assert!(
        build_merged_blob(&local_dt, &stale_dt).unwrap().is_none(),
        "a shallow gap is unmergeable, the admin path re-onboards instead"
    );
}
