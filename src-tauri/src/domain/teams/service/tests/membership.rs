use super::*;

/// `update_member` must enforce the last-admin guard its sibling mutations do:
/// demoting the sole admin is rejected (no admin-less team, no control-log
/// divergence), mirroring `update_member_role`/`remove_member`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_member_guards_the_last_admin() {
    let (_dir, pool, team_id, secret) = team_on_disk().await;
    let founder_pk = derive_public_key(&secret).unwrap();
    let svc = TeamService::with_key(pool.clone(), secret.clone());

    // Demote the sole admin → rejected.
    let demote = svc
        .update_member(&team_id, &founder_pk, "founder", TeamRole::Member)
        .await;
    assert!(
        matches!(demote, Err(TeamError::LastAdmin(_))),
        "demoting the sole admin must be rejected, got {demote:?}"
    );

    // The team is untouched: the founder is still the sole admin.
    let payload = svc.get_team_payload(&team_id).await.unwrap().payload;
    assert_eq!(payload.members.len(), 1);
    assert_eq!(payload.members[0].public_key, founder_pk);
    assert_eq!(payload.members[0].role, TeamRole::Admin);

    pool.close().await;
}

/// Editing a NON-last admin's name and demoting them via `update_member` updates
/// the payload, keeps the control log in parity with it, and the demotion rotates
/// the data key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_member_edits_name_and_demotes_preserving_parity() {
    use crate::domain::teams::{control, envelope};

    let (_dir, pool, team_id, secret) = team_on_disk().await;
    let svc = TeamService::with_key(pool.clone(), secret.clone());

    // A second admin B, so the founder is never the last admin in what follows.
    let b_secret = crypto::test_helpers::generate_secret_key();
    let b_pk = derive_public_key(&b_secret).unwrap();
    svc.add_member(
        &team_id,
        &b_pk,
        &signing_identity_of(&b_secret),
        "b",
        TeamRole::Admin,
    )
    .await
    .expect("add b");

    let assert_parity = |decrypted: &envelope::DecryptedTeam| {
        let r = control::fold::resolve(&decrypted.control_log);
        assert!(r.rejected.is_empty(), "rejected: {:?}", r.rejected);
        assert!(r.pending.is_empty(), "pending: {:?}", r.pending);
        assert_eq!(r.state.member_count(), decrypted.payload.members.len());
        for m in &decrypted.payload.members {
            let resolved = r
                .state
                .member(&m.public_key)
                .unwrap_or_else(|| panic!("member {} missing from fold", m.public_key));
            assert_eq!(resolved.role, m.role, "role parity for {}", m.public_key);
        }
    };

    // Rename B while keeping the admin role: name updates, membership unchanged.
    let before_rename = svc.get_team_payload(&team_id).await.unwrap();
    svc.update_member(&team_id, &b_pk, "b-renamed", TeamRole::Admin)
        .await
        .expect("rename b");
    let after_rename = svc.get_team_payload(&team_id).await.unwrap();
    assert_eq!(
        after_rename
            .payload
            .members
            .iter()
            .find(|m| m.public_key == b_pk)
            .unwrap()
            .name,
        "b-renamed"
    );
    assert_eq!(
        after_rename.team_verifying_key, before_rename.team_verifying_key,
        "a rename with no role change must not rotate the data key"
    );
    assert_parity(&after_rename);

    // Demote B to member: rotates the data key (a fresh `RotateDataKey` op the
    // fold now establishes as the current data key), with parity preserved.
    let data_key_before = after_rename.team_verifying_key.clone();
    svc.update_member(&team_id, &b_pk, "b-renamed", TeamRole::Member)
        .await
        .expect("demote b");
    let after_demote = svc.get_team_payload(&team_id).await.unwrap();
    assert_ne!(
        after_demote.team_verifying_key, data_key_before,
        "demoting an admin must rotate the team data key"
    );
    assert_eq!(
        after_demote
            .payload
            .members
            .iter()
            .find(|m| m.public_key == b_pk)
            .unwrap()
            .role,
        TeamRole::Member
    );
    assert_parity(&after_demote);

    pool.close().await;
}

#[tokio::test]
async fn role_only_demotion_preserves_the_name_and_rotates_the_data_key() {
    let (_dir, pool, team, secret) = team_on_disk().await;
    let founder = derive_public_key(&secret).unwrap();
    let service = TeamService::with_key(pool.clone(), secret);
    let initial = service.get_team_payload(&team).await.unwrap();
    assert!(matches!(
        service
            .update_member_role(&team, &founder, TeamRole::Member)
            .await,
        Err(TeamError::LastAdmin(_))
    ));
    assert_eq!(
        service.get_team_payload(&team).await.unwrap().version,
        initial.version
    );
    let key = add_test_member(&service, &team, TeamRole::Admin).await;
    let before = service.get_team_payload(&team).await.unwrap();
    let (member, _) = service
        .update_member_role(&team, &key, TeamRole::Member)
        .await
        .unwrap();
    assert_eq!(member.name, "Member");
    assert_eq!(member.role, TeamRole::Member);
    let after = service.get_team_payload(&team).await.unwrap();
    assert_ne!(after.team_verifying_key, before.team_verifying_key);
    let saved = after
        .payload
        .members
        .iter()
        .find(|m| m.public_key == key)
        .unwrap();
    assert_eq!(saved.name, "Member");
    assert_eq!(saved.role, TeamRole::Member);
    pool.close().await;
}
