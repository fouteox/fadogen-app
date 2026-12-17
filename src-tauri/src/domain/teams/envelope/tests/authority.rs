use super::*;

/// The current team data key is the one the control-plane fold establishes
/// (`RotateDataKey`), so a blob whose control log carries NO data key has no
/// authority to verify the payload against, decrypt must refuse it.
#[test]
fn decrypt_rejects_a_control_log_without_a_data_key() {
    use crate::domain::teams::control::op::ControlOpKind;

    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
    let (sk, _) = crypto::generate_signing_keypair().unwrap();
    let members = vec![make_member(&admin_pk, "Admin", TeamRole::Admin)];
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

    // A genesis-only control log: the founder self-adds, but nothing rotates a
    // data key into being.
    let (id_sk, id_vk) = crypto::signing_keypair_from_seed(&[3u8; 32]);
    let genesis = ControlOp::signed(
        ControlOpKind::AddMember {
            public_key: admin_pk.clone(),
            signing_identity: crypto::verifying_key_to_base64(&id_vk),
            role: TeamRole::Admin,
        },
        vec![],
        &id_sk,
    );
    let control_log = vec![genesis];
    let anchor = control::test_support::genesis_hash(&control_log);
    let blob = create_team_blob(&members, &snap(&payload), &auth(&sk, &control_log, 1)).unwrap();

    assert!(
        decrypt_team_blob(&blob, &admin_secret, &anchor).is_err(),
        "a control log without a data key has no authority to verify against"
    );
}

/// The data key the fold establishes is the one the payload signature is verified
/// against. A blob whose `RotateDataKey` names a different key than the one that
/// actually signed it is rejected, the signature fails against the folded key.
#[test]
fn decrypt_rejects_a_fold_data_key_that_disagrees_with_the_signing_key() {
    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
    let (sk, _) = crypto::generate_signing_keypair().unwrap();
    let (_, other_vk) = crypto::generate_signing_keypair().unwrap();
    let other_vk_b64 = crypto::verifying_key_to_base64(&other_vk);
    let members = vec![make_member(&admin_pk, "Admin", TeamRole::Admin)];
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

    // The control log rotates to OTHER key, but the blob is signed with `sk`.
    let control_log = control::test_support::control_log(&members, &other_vk_b64);
    let anchor = control::test_support::genesis_hash(&control_log);
    let blob = create_team_blob(&members, &snap(&payload), &auth(&sk, &control_log, 1)).unwrap();

    assert!(
        decrypt_team_blob(&blob, &admin_secret, &anchor).is_err(),
        "the payload signature must verify against the folded data key"
    );
}

/// C2 (#4 containment) at the decrypt boundary: a `RotateDataKey` authored by a
/// NON-admin is rejected by the fold, so it never establishes a data key. The
/// attacker's forged rotation therefore has no authority and the blob is refused,
/// the decrypt-level manifestation of `fold::non_admin_rotate_data_key_is_rejected`.
#[test]
fn decrypt_rejects_a_data_key_forged_by_a_non_admin() {
    use crate::domain::teams::control::op::ControlOpKind;

    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
    let m_secret = crypto::test_helpers::generate_secret_key();
    let m_pk = crypto::test_helpers::get_public_key(&m_secret);

    // The attacker rotates the data key to a key they control and signs the blob
    // with it.
    let (evil_sk, evil_vk) = crypto::generate_signing_keypair().unwrap();
    let evil_vk_b64 = crypto::verifying_key_to_base64(&evil_vk);

    let (admin_id_sk, admin_id_vk) = crypto::signing_keypair_from_seed(&[1u8; 32]);
    let admin_id = crypto::verifying_key_to_base64(&admin_id_vk);
    let (m_id_sk, m_id_vk) = crypto::signing_keypair_from_seed(&[2u8; 32]);
    let m_id = crypto::verifying_key_to_base64(&m_id_vk);

    let genesis = ControlOp::signed(
        ControlOpKind::AddMember {
            public_key: admin_pk.clone(),
            signing_identity: admin_id,
            role: TeamRole::Admin,
        },
        vec![],
        &admin_id_sk,
    );
    let add_m = ControlOp::signed(
        ControlOpKind::AddMember {
            public_key: m_pk.clone(),
            signing_identity: m_id,
            role: TeamRole::Member,
        },
        control::fold::heads(std::slice::from_ref(&genesis)),
        &admin_id_sk,
    );
    // The non-admin member forges the data-key rotation.
    let forged = ControlOp::signed(
        ControlOpKind::RotateDataKey {
            new_team_vk: evil_vk_b64.clone(),
        },
        control::fold::heads(&[genesis.clone(), add_m.clone()]),
        &m_id_sk,
    );
    let control_log = vec![genesis, add_m, forged];
    // The shared genesis IS the pinned anchor, the attack is a same-genesis forged
    // op, not a re-root, so the anchor check passes and the fold must reject it.
    let anchor = control::test_support::genesis_hash(&control_log);

    let members = vec![
        make_member(&admin_pk, "Admin", TeamRole::Admin),
        make_member(&m_pk, "M", TeamRole::Member),
    ];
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
    let blob =
        create_team_blob(&members, &snap(&payload), &auth(&evil_sk, &control_log, 1)).unwrap();

    assert!(
        decrypt_team_blob(&blob, &admin_secret, &anchor).is_err(),
        "a non-admin's forged RotateDataKey gains no authority, so the blob is refused"
    );
}

/// `is_admin` is the fold's verdict, NOT admin-envelope decryptability. A blob whose
/// data-plane member list marks M an admin (so M is an admin-envelope recipient and
/// receives the signing key) while the CONTROL LOG folds M as a plain Member must
/// surface `is_admin == false`, the fold is authoritative.
#[test]
fn decrypt_derives_is_admin_from_the_fold_not_the_envelope() {
    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
    let m_secret = crypto::test_helpers::generate_secret_key();
    let m_pk = crypto::test_helpers::get_public_key(&m_secret);

    let (sk, vk) = crypto::generate_signing_keypair().unwrap();
    let vk_b64 = crypto::verifying_key_to_base64(&vk);

    // CONTROL LOG: M folds as a plain Member.
    let log_members = vec![
        make_member(&admin_pk, "Admin", TeamRole::Admin),
        make_member(&m_pk, "M", TeamRole::Member),
    ];
    let control_log = control::test_support::control_log(&log_members, &vk_b64);
    let anchor = control::test_support::genesis_hash(&control_log);

    // DATA-PLANE member list: M is marked Admin, so M joins the admin envelope and
    // receives the signing key, the divergence under test.
    let dataplane = vec![
        make_member(&admin_pk, "Admin", TeamRole::Admin),
        make_member(&m_pk, "M", TeamRole::Admin),
    ];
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
        members: dataplane.clone(),
        rotation_generation: 0,
    };
    let blob = create_team_blob(&dataplane, &snap(&payload), &auth(&sk, &control_log, 1)).unwrap();

    let dt = decrypt_team_blob(&blob, &m_secret, &anchor).unwrap();
    assert!(
        dt.team_signing_key.is_some(),
        "M is an admin-envelope recipient (data-plane Admin) and holds the key"
    );
    assert!(
        !dt.is_admin,
        "but the fold (Member) is authoritative, so is_admin is false"
    );
}

// NOTE (#4 eclipse / anti-rollback): the historical `eclipse_4_…` RED test that
// lived here asserted standalone-decrypt REJECTION of a removed admin's
// same-genesis forged rotation by a never-informed peer, which is impossible
// (no peer can reject a removal it has no proof of; see ADR 0006/0007). It was
// retired in favor of the achievable, and now enforced
//, properties: containment for informed peers (`fold` remove-wins +
// `decrypt_rejects_a_data_key_forged_by_a_non_admin` above) and RECOVERY for
// eclipsed peers (`listener::eclipse_recovery_reconverges_onto_the_survivors_branch`,
// the C1 regression test).
