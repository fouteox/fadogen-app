use super::*;

/// SECURITY: an undecryptable frame is fully attacker-controlled (its `blob`
/// and `version` are outside the signed envelope) and must NEVER trigger
/// eviction, otherwise a forged message deletes the whole team.
#[test]
fn undecryptable_frame_is_ignored_never_evicts() {
    let forged = Err(TeamError::Crypto("not even valid json".into()));
    assert!(matches!(
        classify_remote_frame(u64::MAX, forged),
        RemoteFrame::Ignore
    ));
}

/// A signature / genesis-anchor failure is also unauthenticated → ignore.
#[test]
fn signature_invalid_frame_is_ignored() {
    let bad = Err(TeamError::SignatureInvalid("forged".into()));
    assert!(matches!(
        classify_remote_frame(10, bad),
        RemoteFrame::Ignore
    ));
}

/// The signed version is authoritative: a frame announced under a version its blob
/// does not sign is not reconciled, and keeps the version its blob signs.
#[test]
fn wire_version_mismatch_is_ignored() {
    let authentic = Ok(decrypted(5, &[SELF_PK, OTHER_PK]));
    assert!(matches!(
        classify_remote_frame(1000, authentic),
        RemoteFrame::Misversioned(5)
    ));
}

/// A frame whose folded member set no longer contains our age public key is flagged
/// `SelfAbsent` (the genuine-vs-replayed-removal decision is the caller's, against
/// our local log).
#[test]
fn authenticated_removal_is_flagged_self_absent() {
    let authentic = Ok(decrypted(5, &[OTHER_PK]));
    assert!(matches!(
        classify_remote_frame(5, authentic),
        RemoteFrame::SelfAbsent(_)
    ));
}

/// An authenticated, version-consistent frame for a current member proceeds.
#[test]
fn authenticated_consistent_frame_is_accepted() {
    let authentic = Ok(decrypted(5, &[SELF_PK, OTHER_PK]));
    assert!(matches!(
        classify_remote_frame(5, authentic),
        RemoteFrame::Accept(_)
    ));
}

/// End-to-end: a real tombstone built by an admin decrypts for the removed
/// member and drives `classify_remote_frame` to `SelfAbsent` (the authenticated
/// removal signal the eviction guard then acts on).
#[test]
fn real_tombstone_is_classified_self_absent() {
    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);
    let removed_secret = crypto::test_helpers::generate_secret_key();
    let removed_pubkey = crypto::test_helpers::get_public_key(&removed_secret);

    let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
    let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);
    // Post-removal members (the removed member is absent). The surviving admin
    // authors the control plane, so they hold the Admin role here.
    let mut admin = member(&admin_pubkey);
    admin.role = TeamRole::Admin;
    let members = vec![admin];
    let control_log = control::test_support::control_log(&members, &vk_b64);
    let anchor = control::test_support::genesis_hash(&control_log);

    let tombstone = envelope::create_tombstone_blob(
        &removed_pubkey,
        &members,
        "T",
        &auth(&signing_key, &control_log, 2),
    )
    .unwrap();

    let decrypt_result = envelope::decrypt_team_blob(&tombstone, &removed_secret, &anchor);
    assert!(matches!(
        classify_remote_frame(2, decrypt_result),
        RemoteFrame::SelfAbsent(_)
    ));
}

/// §9 anti-replay eviction guard: a replayed stale `RemoveMember` must NOT re-evict
/// a member who was re-added since (the re-add is causally later, so it wins the
/// union fold), while a genuine removal we have not applied still evicts.
#[test]
fn evicted_after_union_ignores_a_replayed_removal_of_a_readded_member() {
    use crate::domain::teams::control::op::{ControlOp, ControlOpKind};

    let (f_sk, f_vk) = crypto::signing_keypair_from_seed(&[1u8; 32]);
    let f_id = crypto::verifying_key_to_base64(&f_vk);
    let m_pk = "age-m";

    let add = |pk: &str, id: &str, role, parents| {
        ControlOp::signed(
            ControlOpKind::AddMember {
                public_key: pk.to_string(),
                signing_identity: id.to_string(),
                role,
            },
            parents,
            &f_sk,
        )
    };
    let remove = |pk: &str, parents| {
        ControlOp::signed(
            ControlOpKind::RemoveMember {
                public_key: pk.to_string(),
            },
            parents,
            &f_sk,
        )
    };

    // Genesis (founder admin) → AddMember(M) → RemoveMember(M): the "tombstone" log.
    let g = add("age-f", &f_id, TeamRole::Admin, vec![]);
    let add_m = add(
        m_pk,
        "id-m",
        TeamRole::Member,
        control::fold::heads(std::slice::from_ref(&g)),
    );
    let rm_m = remove(m_pk, control::fold::heads(&[g.clone(), add_m.clone()]));
    let tombstone_log = vec![g.clone(), add_m.clone(), rm_m.clone()];

    // A genuine removal we have NOT applied (our local log lacks the removal) → evict.
    let local_pre_removal = vec![g.clone(), add_m.clone()];
    assert!(
        evicted_after_union(&local_pre_removal, &tombstone_log, m_pk),
        "a removal not yet in our log resolves to evicted"
    );

    // M re-added AFTER the removal in our local log → a replay of the old tombstone
    // must NOT re-evict (the re-add is causally later and wins the union fold).
    let readd_m = add(
        m_pk,
        "id-m",
        TeamRole::Member,
        control::fold::heads(&tombstone_log),
    );
    let local_readded = vec![g, add_m, rm_m, readd_m];
    assert!(
        !evicted_after_union(&local_readded, &tombstone_log, m_pk),
        "a replayed removal must not re-evict a re-added member"
    );
}

/// Control-plane TOFU (#4) end-to-end: `decrypt_team_blob` enforces the pinned
/// genesis anchor, so a frame decrypted against the matching anchor is `Accept`ed
/// while one decrypted against a different pin (a re-rooted forgery) fails decrypt
/// and `classify_remote_frame` ignores it.
#[test]
fn remote_frame_genesis_anchor_is_enforced() {
    let secret = crypto::test_helpers::generate_secret_key();
    let pubkey = crypto::test_helpers::get_public_key(&secret);
    let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
    let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);

    let mut m = member(&pubkey);
    m.role = TeamRole::Admin;
    let members = vec![m];
    let control_log = control::test_support::control_log(&members, &vk_b64);
    let pinned = control::test_support::genesis_hash(&control_log);

    let payload = TeamPayload {
        deployment_sites: vec![],
        site_secret_emissions: vec![],
        site_secret_incidents: vec![],
        retired_integrations: vec![],
        name: "T".to_string(),
        description: None,
        topic_id: None,
        integrations: vec![],
        servers: vec![],
        members: members.clone(),
        rotation_generation: 0,
    };
    let snapshot = crate::domain::teams::crdt::snapshot_from_payload(&payload).unwrap();
    let blob = envelope::create_team_blob(
        &payload.members,
        &snapshot,
        &auth(&signing_key, &control_log, 1),
    )
    .unwrap();

    // Matching pinned genesis → decrypt verifies → Accept.
    assert!(
        matches!(
            classify_remote_frame(1, envelope::decrypt_team_blob(&blob, &secret, &pinned)),
            RemoteFrame::Accept(_)
        ),
        "matching genesis anchor accepts"
    );
    // A different pinned genesis → decrypt rejects → Ignore (never act on a forgery).
    assert!(
        matches!(
            classify_remote_frame(
                1,
                envelope::decrypt_team_blob(&blob, &secret, &"ab".repeat(32))
            ),
            RemoteFrame::Ignore
        ),
        "a mismatched genesis anchor is ignored"
    );
}
