use super::*;

/// PARITY (the P2.1b gate): the control log produced by the REAL write path folds
/// to exactly the data-plane member set, same public keys, roles, and pinned
/// signing identities, so the P2 cutover can swap the authority source (key chain
/// + payload → the fold) without changing the resolved membership. Exercises the
/// whole producer surface: genesis, `AddMember`, `ChangeRole`, and an admin
/// `RemoveMember` (which also emits a `RotateDataKey`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn control_log_folds_to_the_data_plane_member_set() {
    use crate::domain::teams::control;

    let (_dir, pool, team_id, secret) = team_on_disk().await;

    let svc = TeamService::with_key(pool.clone(), secret);

    // Two new members, each with a real (mnemonic-derived) signing identity.
    let b_secret = crypto::test_helpers::generate_secret_key();
    let b_pk = derive_public_key(&b_secret).unwrap();
    let c_secret = crypto::test_helpers::generate_secret_key();
    let c_pk = derive_public_key(&c_secret).unwrap();

    svc.add_member(
        &team_id,
        &b_pk,
        &signing_identity_of(&b_secret),
        "b",
        TeamRole::Member,
    )
    .await
    .expect("add b");
    svc.add_member(
        &team_id,
        &c_pk,
        &signing_identity_of(&c_secret),
        "c",
        TeamRole::Admin,
    )
    .await
    .expect("add c");
    svc.update_member_role(&team_id, &b_pk, TeamRole::Admin)
        .await
        .expect("promote b"); // ChangeRole
    let before = svc
        .get_team_payload(&team_id)
        .await
        .unwrap()
        .team_verifying_key;
    svc.remove_member(&team_id, &c_pk).await.expect("remove c"); // RemoveMember + RotateDataKey

    let decrypted = svc.get_team_payload(&team_id).await.unwrap();
    let resolution = control::fold::resolve(&decrypted.control_log);

    // The whole produced log is authorized and causally complete.
    assert!(
        resolution.rejected.is_empty(),
        "no op should be rejected: {:?}",
        resolution.rejected
    );
    assert!(
        resolution.pending.is_empty(),
        "no op should be pending: {:?}",
        resolution.pending
    );

    // Parity on the authority projection: public key -> (role, signing identity).
    assert_eq!(
        resolution.state.member_count(),
        decrypted.payload.members.len(),
        "member counts must match"
    );
    for m in &decrypted.payload.members {
        let resolved = resolution
            .state
            .member(&m.public_key)
            .unwrap_or_else(|| panic!("member {} missing from the fold", m.public_key));
        assert_eq!(resolved.role, m.role, "role parity for {}", m.public_key);
        assert_eq!(
            resolved.signing_identity, m.signing_identity,
            "identity parity for {}",
            m.public_key
        );
    }

    assert_ne!(before, decrypted.team_verifying_key);
    assert_eq!(
        resolution.state.data_key(),
        Some(decrypted.team_verifying_key.as_str())
    );

    pool.close().await;
}

/// The control-plane TOFU anchor (`trusted_genesis_hash`) is pinned at team
/// creation and equals the hash of the genesis op carried in the blob's control
/// log, the immutable root a peer authenticates remote frames against.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn genesis_anchor_is_pinned_at_create() {
    use crate::domain::teams::control;
    use crate::domain::teams::repository::TeamRepository;

    let (_dir, pool, team_id, secret) = team_on_disk().await;

    let pinned = TeamRepository::new(pool.clone())
        .get_trusted_genesis_hash(&team_id)
        .await
        .unwrap()
        .expect("genesis anchor pinned at create");

    let svc = TeamService::with_key(pool.clone(), secret);
    let decrypted = svc.get_team_payload(&team_id).await.unwrap();
    let genesis = control::fold::genesis(&decrypted.control_log)
        .expect("blob carries a genesis op")
        .id()
        .to_hex();

    assert_eq!(
        pinned, genesis,
        "the pinned anchor matches the blob's genesis"
    );
    pool.close().await;
}

/// At creation the control log carries a `RotateDataKey` right after the genesis,
/// so the fold's `data_key()` equals the team verifying key from the very first
/// blob, making the control plane the single source of truth for the key that
/// signs the payload (the P2.3 authority cutover).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_seeds_the_initial_data_key_into_the_control_log() {
    use crate::domain::teams::control;

    let (_dir, pool, team_id, secret) = team_on_disk().await;
    let svc = TeamService::with_key(pool.clone(), secret);
    let decrypted = svc.get_team_payload(&team_id).await.unwrap();

    let resolution = control::fold::resolve(&decrypted.control_log);
    assert_eq!(
        resolution.state.data_key(),
        Some(decrypted.team_verifying_key.as_str()),
        "the genesis is immediately followed by a RotateDataKey for the signing key"
    );
    pool.close().await;
}
