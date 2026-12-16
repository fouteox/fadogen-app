use super::*;

/// A real removal transition over ONE genesis-anchored log: A2 removes admin A1 and
/// rotates the data key K1→K2 (a `RemoveMember(A1)` + `RotateDataKey(K2)` extending
/// the v1 log). At v2 the fold drops A1 and establishes K2; the v2 blob is signed by
/// K2 and addressed to the post-removal members only, so A1 (an outer recipient and
/// member at v1) can no longer decrypt it.
#[test]
fn rotation_changes_the_data_key_and_drops_the_removed_admin() {
    use crate::domain::teams::control::op::{ControlOp, ControlOpKind};

    let a1_secret = crypto::test_helpers::generate_secret_key();
    let a1_pk = crypto::test_helpers::get_public_key(&a1_secret);
    let a2_secret = crypto::test_helpers::generate_secret_key();
    let a2_pk = crypto::test_helpers::get_public_key(&a2_secret);
    let m_secret = crypto::test_helpers::generate_secret_key();
    let m_pk = crypto::test_helpers::get_public_key(&m_secret);

    // Control-plane identities (A1 founder; A2 authors the removal + rotation).
    let (a1_id_sk, a1_id_vk) = crypto::signing_keypair_from_seed(&[11u8; 32]);
    let a1_id = crypto::verifying_key_to_base64(&a1_id_vk);
    let (a2_id_sk, a2_id_vk) = crypto::signing_keypair_from_seed(&[12u8; 32]);
    let a2_id = crypto::verifying_key_to_base64(&a2_id_vk);

    // Two data keys: K1 (v1) and K2 (after the rotation).
    let (sk1, vk1) = crypto::generate_signing_keypair().unwrap();
    let vk1_b64 = crypto::verifying_key_to_base64(&vk1);
    let (sk2, vk2) = crypto::generate_signing_keypair().unwrap();
    let vk2_b64 = crypto::verifying_key_to_base64(&vk2);

    let add = |sk: &ed25519_dalek::SigningKey, pk: &str, id: &str, role, parents| {
        ControlOp::signed(
            ControlOpKind::AddMember {
                public_key: pk.to_string(),
                signing_identity: id.to_string(),
                role,
            },
            parents,
            sk,
        )
    };
    let rotate = |sk: &ed25519_dalek::SigningKey, vk: &str, parents| {
        ControlOp::signed(
            ControlOpKind::RotateDataKey {
                new_team_vk: vk.to_string(),
            },
            parents,
            sk,
        )
    };

    // v1 log: A1 founds, adds A2 (admin) + M (member), rotates in K1.
    let g = add(&a1_id_sk, &a1_pk, &a1_id, TeamRole::Admin, vec![]);
    let add_a2 = add(
        &a1_id_sk,
        &a2_pk,
        &a2_id,
        TeamRole::Admin,
        control::fold::heads(std::slice::from_ref(&g)),
    );
    let add_m = add(
        &a1_id_sk,
        &m_pk,
        "id-m",
        TeamRole::Member,
        control::fold::heads(&[g.clone(), add_a2.clone()]),
    );
    let rot_k1 = rotate(
        &a1_id_sk,
        &vk1_b64,
        control::fold::heads(&[g.clone(), add_a2.clone(), add_m.clone()]),
    );
    let v1_log = vec![g.clone(), add_a2, add_m, rot_k1];
    let anchor = control::test_support::genesis_hash(&v1_log);

    // v1 blob is decryptable by A1 (a recipient + member at v1).
    let members_v1 = vec![
        make_member(&a1_pk, "A1", TeamRole::Admin),
        make_member(&a2_pk, "A2", TeamRole::Admin),
        make_member(&m_pk, "M", TeamRole::Member),
    ];
    let payload_v1 = TeamPayload {
        deployment_sites: vec![],
        site_secret_emissions: vec![],
        site_secret_incidents: vec![],
        retired_integrations: vec![],
        name: "Team".to_string(),
        description: None,
        topic_id: None,
        integrations: vec![],
        servers: vec![],
        members: members_v1.clone(),
        rotation_generation: 0,
    };
    let blob_v1 =
        create_team_blob(&members_v1, &snap(&payload_v1), &auth(&sk1, &v1_log, 1)).unwrap();
    let a1_v1 = decrypt_team_blob(&blob_v1, &a1_secret, &anchor).unwrap();
    assert!(a1_v1.is_member, "A1 is a member at v1");
    assert_eq!(a1_v1.team_verifying_key, vk1_b64, "v1 data key is K1");

    // v2: A2 removes A1 and rotates the data key to K2 (extending the SAME log).
    let remove_a1 = ControlOp::signed(
        ControlOpKind::RemoveMember {
            public_key: a1_pk.clone(),
        },
        control::fold::heads(&v1_log),
        &a2_id_sk,
    );
    let mut v2_log = v1_log;
    v2_log.push(remove_a1);
    let rot_k2 = rotate(&a2_id_sk, &vk2_b64, control::fold::heads(&v2_log));
    v2_log.push(rot_k2);

    let members_v2 = vec![
        make_member(&a2_pk, "A2", TeamRole::Admin),
        make_member(&m_pk, "M", TeamRole::Member),
    ];
    let payload_v2 = TeamPayload {
        deployment_sites: vec![],
        site_secret_emissions: vec![],
        site_secret_incidents: vec![],
        retired_integrations: vec![],
        members: members_v2.clone(),
        ..payload_v1
    };
    let blob_v2 =
        create_team_blob(&members_v2, &snap(&payload_v2), &auth(&sk2, &v2_log, 2)).unwrap();

    // A2 decrypts v2: admin, holds the new K2 signing key, sees K2 as the data key.
    let a2_v2 = decrypt_team_blob(&blob_v2, &a2_secret, &anchor).unwrap();
    assert!(a2_v2.is_admin && a2_v2.is_member);
    assert!(a2_v2.team_signing_key.is_some());
    assert_eq!(
        a2_v2.team_verifying_key, vk2_b64,
        "the rotation changed K1 → K2"
    );

    // The fold has genuinely dropped A1, and A1 (not a v2 recipient) cannot decrypt.
    assert!(
        control::fold::resolve(&v2_log)
            .state
            .member(&a1_pk)
            .is_none(),
        "the removed admin is gone from the fold"
    );
    assert!(
        decrypt_team_blob(&blob_v2, &a1_secret, &anchor).is_err(),
        "the removed admin can no longer decrypt the rotated blob"
    );
}
