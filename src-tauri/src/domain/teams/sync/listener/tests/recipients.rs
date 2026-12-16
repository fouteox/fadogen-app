use super::*;

/// Two shallow branches each removed a different member at the same generation,
/// and the loser also holds an incident the winner lacks. The loser's re-signed
/// blob revokes both members, so it must also advance the generation for the
/// removal only it carries, as the winner's own reconciliation does.
#[test]
fn loser_blob_advances_the_generation_for_a_removal_only_it_carries() {
    use crate::domain::servers::deployment::secrets::{
        IncidentCoverage, IncidentKind, SecretIncident,
    };
    use crate::domain::teams::crdt;

    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin = TeamMember {
        public_key: crypto::test_helpers::get_public_key(&admin_secret),
        name: "admin".to_string(),
        role: TeamRole::Admin,
        added_at: "2025-01-01T00:00:00Z".to_string(),
        signing_identity: String::new(),
    };
    let first_pk =
        crypto::test_helpers::get_public_key(&crypto::test_helpers::generate_secret_key());
    let second_pk =
        crypto::test_helpers::get_public_key(&crypto::test_helpers::generate_secret_key());
    let (founder_sk, founder_vk) = crypto::generate_signing_keypair().unwrap();
    let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();

    // One shared history, then each branch removes a different member.
    let mut base = vec![op(
        ControlOpKind::AddMember {
            public_key: admin.public_key.clone(),
            signing_identity: crypto::verifying_key_to_base64(&founder_vk),
            role: TeamRole::Admin,
        },
        vec![],
        &founder_sk,
    )];
    for pk in [&first_pk, &second_pk] {
        let parents = vec![base.last().unwrap().id()];
        base.push(add_op(
            pk,
            &format!("id-{pk}"),
            TeamRole::Member,
            parents,
            &founder_sk,
        ));
    }
    let parents = vec![base.last().unwrap().id()];
    base.push(op(
        ControlOpKind::RotateDataKey {
            new_team_vk: crypto::verifying_key_to_base64(&verifying_key),
        },
        parents,
        &founder_sk,
    ));
    let anchor = control::test_support::genesis_hash(&base);
    let removing = |public_key: &str| {
        let mut log = base.clone();
        let parents = vec![log.last().unwrap().id()];
        log.push(op(
            ControlOpKind::RemoveMember {
                public_key: public_key.to_string(),
            },
            parents,
            &founder_sk,
        ));
        log
    };
    let branch = |log: &[ControlOp], kept: &str, incidents: Vec<SecretIncident>| {
        let payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: incidents,
            retired_integrations: Vec::new(),
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: vec![admin.clone(), member(kept)],
            rotation_generation: 1,
        };
        let snap = crdt::snapshot_from_payload(&payload).unwrap();
        let blob = envelope::create_team_blob(&payload.members, &snap, &auth(&signing_key, log, 1))
            .unwrap();
        envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap()
    };
    let incident = SecretIncident {
        id: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb".to_string(),
        coverage: IncidentCoverage::Site("11111111-1111-4111-8111-111111111111".to_string()),
        kind: IncidentKind::Disclosure,
    };
    let winner = branch(&removing(&first_pk), &second_pk, vec![]);
    let loser = branch(&removing(&second_pk), &first_pk, vec![incident]);

    let (blob, _) = build_loser_blob(&loser, &winner)
        .unwrap()
        .expect("the loser holds an incident the winner lacks");
    let carried = envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap();
    assert!(
        carried
            .payload
            .members
            .iter()
            .all(|m| m.public_key != first_pk && m.public_key != second_pk),
        "each branch's removal revokes its member"
    );
    assert_eq!(
        carried.payload.rotation_generation, 2,
        "the removal only the loser carried advances the generation"
    );
}

/// #6, CONFIDENTIALITY fail-closed on the shallow-gap path: a member the folded
/// control plane REJECTS but BOTH data planes still list (a CRDT-resurrected entry)
/// must be clamped out of the sealed blob's age recipients, even though the retain
/// step drops no one (both sides agree on the member list). Before the fix the
/// `dropped == 0` early-return ran BEFORE the fold clamp, so `build_winner_blob`
/// returned `None` and the caller re-pushed a local blob that still encrypted for the
/// rejected member.
#[test]
fn build_winner_blob_clamps_a_fold_rejected_recipient() {
    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
    let ghost_secret = crypto::test_helpers::generate_secret_key();
    let ghost_pk = crypto::test_helpers::get_public_key(&ghost_secret);

    let (a_id_sk, a_id_vk) = crypto::signing_keypair_from_seed(&[11u8; 32]);
    let a_id = crypto::verifying_key_to_base64(&a_id_vk);
    let (vk_sk, vk) = crypto::generate_signing_keypair().unwrap();
    let vk_b64 = crypto::verifying_key_to_base64(&vk);

    // Control log: A founds + rotates to vk, admits GHOST, then removes GHOST, so
    // the fold lists ONLY A, with data key vk.
    let g = add_op(&admin_pk, &a_id, TeamRole::Admin, vec![], &a_id_sk);
    let rot0 = op(
        ControlOpKind::RotateDataKey {
            new_team_vk: vk_b64.clone(),
        },
        control::fold::heads(std::slice::from_ref(&g)),
        &a_id_sk,
    );
    let add_ghost = add_op(
        &ghost_pk,
        "id-ghost",
        TeamRole::Member,
        control::fold::heads(&[g.clone(), rot0.clone()]),
        &a_id_sk,
    );
    let rm_ghost = op(
        ControlOpKind::RemoveMember {
            public_key: ghost_pk.clone(),
        },
        control::fold::heads(&[g.clone(), rot0.clone(), add_ghost.clone()]),
        &a_id_sk,
    );
    let control_log = vec![g.clone(), rot0, add_ghost, rm_ghost];
    let anchor = g.id().to_hex();
    assert!(
        control::fold::resolve(&control_log)
            .state
            .member(&ghost_pk)
            .is_none(),
        "the fold rejects GHOST"
    );

    // BOTH data planes still list GHOST (a resurrected entry the retain won't drop).
    let mut admin_m = member(&admin_pk);
    admin_m.role = TeamRole::Admin;
    admin_m.signing_identity = a_id.clone();
    let members = vec![admin_m, member(&ghost_pk)];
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
        rotation_generation: 4,
    };
    let snapshot = crdt::snapshot_from_payload(&payload).unwrap();

    let view = |signing: bool| DecryptedTeam {
        payload: payload.clone(),
        snapshot: snapshot.clone(),
        is_admin: true,
        is_member: true,
        version: 3,
        team_verifying_key: vk_b64.clone(),
        team_signing_key: signing.then(|| {
            use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
            BASE64.encode(vk_sk.to_bytes())
        }),
        control_log: control_log.clone(),
    };
    let local = view(true);
    let remote = view(false);

    // Retain drops no one (both list the same members), but the fold clamp drops
    // GHOST → a blob IS produced (not None), with the generation advanced.
    let (blob, _version) = build_winner_blob(&local, &remote)
        .unwrap()
        .expect("the fold-rejected member must force a clamped blob, not a None re-push");

    let sealed = envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap();
    assert!(
        !sealed
            .payload
            .members
            .iter()
            .any(|m| m.public_key == ghost_pk),
        "GHOST is clamped out of the sealed member list"
    );
    assert_eq!(
        sealed.payload.rotation_generation, 5,
        "the align-drop advances the rotation generation (was 4, +1 for GHOST)"
    );
    assert!(
        envelope::decrypt_team_blob(&blob, &ghost_secret, &anchor).is_err(),
        "GHOST is no longer an age recipient of the sealed blob (confidentiality)"
    );
}
