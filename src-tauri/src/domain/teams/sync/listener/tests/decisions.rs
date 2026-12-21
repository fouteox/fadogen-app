use super::*;

/// #4, the composition runs the fork-authority GATE before `crdt::compare`. The
/// eclipse fixture materializes a real fork: the eclipsed victim's forged branch
/// (`evil`) LOST to the survivor's (`legit`), so regardless of the data-plane
/// causality the decision must be to converge onto the survivor (never adopt the
/// forgery, never re-push the loser as authoritative). And the reverse, a stale
/// frame carrying the losing branch, is kept-and-re-pushed, not adopted.
#[test]
fn decide_reconcile_gates_fork_authority_before_crdt() {
    let fx = eclipse_fixture(TeamRole::Member);
    let v = |blob: &str| envelope::decrypt_team_blob(blob, &fx.victim_secret, &fx.anchor).unwrap();
    let v1 = v(&fx.blob_v1);
    let evil = v(&fx.evil_blob);
    let legit = v(&fx.legit_blob);

    // Our branch lost the fork → converge onto the survivor (§7 recovery), even
    // though nothing about the data-plane version vectors was consulted.
    assert_eq!(
        decide_reconcile("t", &evil, &legit).unwrap(),
        ReconcileAction::ConvergeOntoRemote,
        "an eclipsed peer converges onto the survivor's branch"
    );
    // The remote frame carries the losing branch → keep ours, re-push so it recovers.
    assert_eq!(
        decide_reconcile("t", &legit, &evil).unwrap(),
        ReconcileAction::KeepAndRepush,
        "a stale/forged frame is never adopted over the surviving branch"
    );
    // Same authority, identical history → keep quiet.
    assert_eq!(
        decide_reconcile("t", &v1, &v1).unwrap(),
        ReconcileAction::KeepQuiet
    );
}

/// #5, an ALIGNED fork whose remote data plane is causally newer but does NOT
/// carry every local control op must CONVERGE (union + re-sign), never adopt
/// verbatim: adopting would silently drop the local-only op (here a `RemoveMember`).
/// When the remote log does cover ours, the verbatim adoption is safe.
#[test]
fn decide_reconcile_converges_when_the_remote_log_does_not_cover_ours() {
    let (f_sk, f_vk) = crypto::signing_keypair_from_seed(&[1u8; 32]);
    let f_id = crypto::verifying_key_to_base64(&f_vk);
    let (_, vk0) = crypto::generate_signing_keypair().unwrap();
    let vk0_b64 = crypto::verifying_key_to_base64(&vk0);

    // Shared base log: founder admin + a member + a rotation (the aligned data key).
    let g = add_op("age-f", &f_id, TeamRole::Admin, vec![], &f_sk);
    let add_m = add_op(
        "age-m",
        "id-m",
        TeamRole::Member,
        control::fold::heads(std::slice::from_ref(&g)),
        &f_sk,
    );
    let rot0 = op(
        ControlOpKind::RotateDataKey {
            new_team_vk: vk0_b64.clone(),
        },
        control::fold::heads(&[g.clone(), add_m.clone()]),
        &f_sk,
    );
    let base_log = vec![g, add_m, rot0];

    // Local carries an extra RemoveMember the remote never saw.
    let rm_m = op(
        ControlOpKind::RemoveMember {
            public_key: "age-m".to_string(),
        },
        control::fold::heads(&base_log),
        &f_sk,
    );
    let mut local_log = base_log.clone();
    local_log.push(rm_m);

    // Data plane: remote is a strict descendant of local → RemoteNewer.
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
        members: vec![],
        rotation_generation: 0,
    };
    let local_snap = crdt::snapshot_from_payload(&base_payload).unwrap();
    let mut newer = crdt::hydrate(&local_snap).unwrap();
    newer.name = "newer".to_string();
    let remote_snap = crdt::apply_onto(&local_snap, &newer).unwrap();

    // Not covered: remote lacks our RemoveMember → converge, preserve the removal.
    let local = view(local_log, local_snap.clone(), false, Some(&vk0_b64));
    let remote = view(base_log.clone(), remote_snap.clone(), false, Some(&vk0_b64));
    assert_eq!(
        fork_authority(&local, &remote),
        ForkAuthority::Aligned,
        "same data key on both sides"
    );
    assert!(!remote_log_covers(&local, &remote));
    assert_eq!(
        decide_reconcile("t", &local, &remote).unwrap(),
        ReconcileAction::ConvergeOntoRemote,
        "a newer remote that would drop our removal must converge, not adopt"
    );

    // Covered: local's log is a subset of the remote's → verbatim adoption is safe.
    let covered_local = view(base_log.clone(), local_snap, false, Some(&vk0_b64));
    let covering_remote = view(base_log, remote_snap, false, Some(&vk0_b64));
    assert!(remote_log_covers(&covered_local, &covering_remote));
    assert_eq!(
        decide_reconcile("t", &covered_local, &covering_remote).unwrap(),
        ReconcileAction::AdoptRemote
    );
}

/// #11, a REALISTIC `Unresolved` (not the synthetic junk-key state): two peers each
/// hold a self-consistent branch whose data-key rotation the OTHER branch's
/// concurrent removal strikes, so the union folds back to the shared base key that
/// NEITHER blob signs with. The fail-closed arm keeps ours and does nothing.
#[test]
fn decide_reconcile_fails_closed_on_a_reachable_unresolved_fork() {
    let (f_sk, f_vk) = crypto::signing_keypair_from_seed(&[1u8; 32]);
    let f_id = crypto::verifying_key_to_base64(&f_vk);
    let (a_sk, a_vk) = crypto::signing_keypair_from_seed(&[2u8; 32]);
    let a_id = crypto::verifying_key_to_base64(&a_vk);
    let (b_sk, b_vk) = crypto::signing_keypair_from_seed(&[3u8; 32]);
    let b_id = crypto::verifying_key_to_base64(&b_vk);

    // Founder F admits A and B (admins) and rotates to the shared base key vk0.
    let (_, vk0) = crypto::generate_signing_keypair().unwrap();
    let (_, vk_a) = crypto::generate_signing_keypair().unwrap();
    let (_, vk_b) = crypto::generate_signing_keypair().unwrap();
    let vk0_b64 = crypto::verifying_key_to_base64(&vk0);
    let vk_a_b64 = crypto::verifying_key_to_base64(&vk_a);
    let vk_b_b64 = crypto::verifying_key_to_base64(&vk_b);

    let g = add_op("age-f", &f_id, TeamRole::Admin, vec![], &f_sk);
    let add_a = add_op(
        "age-a",
        &a_id,
        TeamRole::Admin,
        control::fold::heads(std::slice::from_ref(&g)),
        &f_sk,
    );
    let add_b = add_op(
        "age-b",
        &b_id,
        TeamRole::Admin,
        control::fold::heads(&[g.clone(), add_a.clone()]),
        &f_sk,
    );
    let rot0 = op(
        ControlOpKind::RotateDataKey {
            new_team_vk: vk0_b64.clone(),
        },
        control::fold::heads(&[g.clone(), add_a.clone(), add_b.clone()]),
        &f_sk,
    );
    let base_log = vec![g, add_a, add_b, rot0];
    let head = control::fold::heads(&base_log);

    // Local branch: A rotates to vk_a; F concurrently removes B.
    let rot_a = op(
        ControlOpKind::RotateDataKey {
            new_team_vk: vk_a_b64.clone(),
        },
        head.clone(),
        &a_sk,
    );
    let rm_b = op(
        ControlOpKind::RemoveMember {
            public_key: "age-b".to_string(),
        },
        head.clone(),
        &f_sk,
    );
    let mut local_log = base_log.clone();
    local_log.extend([rm_b, rot_a]);
    // Local folds to vk_a (B removed, A's rotation is the latest surviving one).
    assert_eq!(
        control::fold::resolve(&local_log).state.data_key(),
        Some(vk_a_b64.as_str())
    );

    // Remote branch: B rotates to vk_b; F concurrently removes A.
    let rot_b = op(
        ControlOpKind::RotateDataKey {
            new_team_vk: vk_b_b64.clone(),
        },
        head.clone(),
        &b_sk,
    );
    let rm_a = op(
        ControlOpKind::RemoveMember {
            public_key: "age-a".to_string(),
        },
        head,
        &f_sk,
    );
    let mut remote_log = base_log.clone();
    remote_log.extend([rm_a, rot_b]);
    assert_eq!(
        control::fold::resolve(&remote_log).state.data_key(),
        Some(vk_b_b64.as_str())
    );

    // The union strikes BOTH rotations (each author removed concurrently), folding
    // to vk0, neither branch's signing key.
    let union = control::fold::union(&local_log, &remote_log);
    assert_eq!(
        control::fold::resolve(&union).state.data_key(),
        Some(vk0_b64.as_str())
    );

    let local = view(local_log, Vec::new(), true, Some(&vk_a_b64));
    let remote = view(remote_log, Vec::new(), true, Some(&vk_b_b64));
    assert_eq!(fork_authority(&local, &remote), ForkAuthority::Unresolved);
    assert_eq!(
        decide_reconcile("t", &local, &remote).unwrap(),
        ReconcileAction::KeepQuiet,
        "an unresolved fork fails closed: keep ours, adopt/re-push nothing"
    );
}

/// #12, convergence/termination: once two admins have each signed a merge of the
/// same concurrent divergence, the two merged views are same-authority (Aligned)
/// and the pair reaches a fixed point, `decide_reconcile` of a merged view against
/// itself is `KeepQuiet`, so there is no perpetual re-push (live-lock) between them.
#[test]
fn decide_reconcile_reaches_a_fixed_point_after_a_merge() {
    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
    let (id_sk, id_vk) = crypto::signing_keypair_from_seed(&[7u8; 32]);
    let id_b64 = crypto::verifying_key_to_base64(&id_vk);
    let mut admin = member(&admin_pk);
    admin.role = TeamRole::Admin;
    admin.signing_identity = id_b64.clone();

    let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
    let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);
    let genesis = ControlOp::signed(
        ControlOpKind::AddMember {
            public_key: admin_pk.clone(),
            signing_identity: id_b64,
            role: TeamRole::Admin,
        },
        vec![],
        &id_sk,
    );
    let rot0 = op(
        ControlOpKind::RotateDataKey {
            new_team_vk: vk_b64.clone(),
        },
        control::fold::heads(std::slice::from_ref(&genesis)),
        &id_sk,
    );
    let control_log = vec![genesis.clone(), rot0];
    let anchor = genesis.id().to_hex();

    // Two concurrent data-plane edits off a shared base (mergeable).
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

    let mk = |payload: TeamPayload, snap: Vec<u8>| DecryptedTeam {
        payload,
        snapshot: snap,
        is_admin: true,
        is_member: true,
        version: 5,
        team_verifying_key: vk_b64.clone(),
        team_signing_key: Some({
            use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
            BASE64.encode(signing_key.to_bytes())
        }),
        control_log: control_log.clone(),
    };
    let local = mk(lp, local_snap);
    let remote = mk(rp, remote_snap);

    // Both admins merge the SAME divergence (order-swapped). Both merged blobs carry
    // the same authority and converge, never a perpetual RemoteStale re-push.
    let (merged_lr, _) = build_merged_blob(&local, &remote).unwrap().unwrap();
    let (merged_rl, _) = build_merged_blob(&remote, &local).unwrap().unwrap();
    let view_lr = envelope::decrypt_team_blob(&merged_lr, &admin_secret, &anchor).unwrap();
    let view_rl = envelope::decrypt_team_blob(&merged_rl, &admin_secret, &anchor).unwrap();

    assert_eq!(
        fork_authority(&view_lr, &view_rl),
        ForkAuthority::Aligned,
        "the two independently-signed merges share one authority"
    );
    // A merged view against itself is a fixed point, no re-push, no oscillation.
    assert_eq!(
        decide_reconcile("t", &view_lr, &view_lr).unwrap(),
        ReconcileAction::KeepQuiet
    );
}
