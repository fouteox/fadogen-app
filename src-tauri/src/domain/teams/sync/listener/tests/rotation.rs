use super::*;

/// Concurrent DUAL `RotateDataKey` (defect #8): the merge signs with the data key
/// the UNIONED control log folds to (a deterministic sibling), so the merged blob
/// decrypts for every peer instead of bricking under the fold-authoritative parity.
/// The merging admin holds both branches' signing keys (admin on both), so whichever
/// sibling the fold selects, `merge_signing_material` can sign it.
#[test]
fn build_merged_blob_signs_a_dual_rotation_with_the_folded_data_key() {
    use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};

    use crate::domain::teams::control::op::{ControlOp, ControlOpKind};

    // Real admin age key, build_merged_blob seals the outer envelope for it.
    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
    let (id_sk, id_vk) = crypto::signing_keypair_from_seed(&[5u8; 32]);
    let id_b64 = crypto::verifying_key_to_base64(&id_vk);
    let mut admin = member(&admin_pk);
    admin.role = TeamRole::Admin;
    admin.signing_identity = id_b64.clone();

    // Shared prefix: genesis + initial RotateDataKey(vk0).
    let (_, vk0) = crypto::generate_signing_keypair().unwrap();
    let genesis = ControlOp::signed(
        ControlOpKind::AddMember {
            public_key: admin_pk.clone(),
            signing_identity: id_b64,
            role: TeamRole::Admin,
        },
        vec![],
        &id_sk,
    );
    let rot0 = ControlOp::signed(
        ControlOpKind::RotateDataKey {
            new_team_vk: crypto::verifying_key_to_base64(&vk0),
        },
        control::fold::heads(std::slice::from_ref(&genesis)),
        &id_sk,
    );
    let base_head = control::fold::heads(&[genesis.clone(), rot0.clone()]);

    // Two concurrent sibling rotations off the same head.
    let (sk_a, vk_a) = crypto::generate_signing_keypair().unwrap();
    let (sk_b, vk_b) = crypto::generate_signing_keypair().unwrap();
    let vk_a_b64 = crypto::verifying_key_to_base64(&vk_a);
    let vk_b_b64 = crypto::verifying_key_to_base64(&vk_b);
    let rot_a = ControlOp::signed(
        ControlOpKind::RotateDataKey {
            new_team_vk: vk_a_b64.clone(),
        },
        base_head.clone(),
        &id_sk,
    );
    let rot_b = ControlOp::signed(
        ControlOpKind::RotateDataKey {
            new_team_vk: vk_b_b64.clone(),
        },
        base_head,
        &id_sk,
    );

    // Concurrent-but-mergeable Loro snapshots off a shared base.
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
    let base = crdt::snapshot_from_payload(&base_payload).unwrap();
    let mut lp = crdt::hydrate(&base).unwrap();
    lp.name = "L".to_string();
    let local_snap = crdt::apply_onto(&base, &lp).unwrap();
    let mut rp = crdt::hydrate(&base).unwrap();
    rp.description = Some("R".to_string());
    let remote_snap = crdt::apply_onto(&base, &rp).unwrap();

    // The admin holds BOTH sibling signing keys (admin on both branches).
    let local_dt = DecryptedTeam {
        payload: lp,
        snapshot: local_snap,
        is_admin: true,
        is_member: true,
        version: 5,
        team_verifying_key: vk_a_b64.clone(),
        team_signing_key: Some(BASE64.encode(sk_a.to_bytes())),
        control_log: vec![genesis.clone(), rot0.clone(), rot_a],
    };
    let remote_dt = DecryptedTeam {
        payload: rp,
        snapshot: remote_snap,
        is_admin: true,
        is_member: true,
        version: 5,
        team_verifying_key: vk_b_b64.clone(),
        team_signing_key: Some(BASE64.encode(sk_b.to_bytes())),
        control_log: vec![genesis.clone(), rot0, rot_b],
    };

    // The fold deterministically selects one sibling as the merged data key.
    let union = control::fold::union(&local_dt.control_log, &remote_dt.control_log);
    let folded_key = control::fold::resolve(&union)
        .state
        .data_key()
        .unwrap()
        .to_string();
    assert!(folded_key == vk_a_b64 || folded_key == vk_b_b64);
    let anchor = genesis.id().to_hex();

    let (merged_blob, _v) = build_merged_blob(&local_dt, &remote_dt)
        .unwrap()
        .expect("a dual rotation merges, signing with the folded data key");

    // The merged blob decrypts and its data key is the one the fold selected.
    let merged = envelope::decrypt_team_blob(&merged_blob, &admin_secret, &anchor).unwrap();
    assert_eq!(
        merged.team_verifying_key, folded_key,
        "the merge signs with the data key the unioned log folds to (no brick)"
    );

    // #8 end-to-end through the fork-authority gate: both original branches
    // converge onto the merge (never `RemoteStale`), and pushing the losing
    // original back at a converged peer is rejected instead of re-forking.
    for side in [&local_dt, &remote_dt] {
        let expected = if side.team_verifying_key == folded_key {
            ForkAuthority::Aligned
        } else {
            ForkAuthority::LocalSuperseded
        };
        assert_eq!(fork_authority(side, &merged), expected);
    }
    let loser = if folded_key == vk_a_b64 {
        &remote_dt
    } else {
        &local_dt
    };
    assert_eq!(fork_authority(&merged, loser), ForkAuthority::RemoteStale);
}
