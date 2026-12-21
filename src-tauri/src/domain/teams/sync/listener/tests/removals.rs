use super::*;

/// Headline of the adversarial review: when an unmergeable shallow gap divergence
/// has the loser carrying a member REMOVAL the winner lacks, the winner must NOT
/// adopt verbatim (that would re-admit the removed member). `build_winner_blob`
/// preserves the removal (remove-wins) and accumulates the generation, and is a
/// no-op when there is no extra removal to apply.
#[test]
fn unmergeable_winner_preserves_a_concurrent_removal() {
    use crate::domain::teams::crdt;

    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
    let admin = TeamMember {
        public_key: admin_pk,
        name: "admin".to_string(),
        role: TeamRole::Admin,
        added_at: "2025-01-01T00:00:00Z".to_string(),
        signing_identity: String::new(),
    };
    let kept_pk =
        crypto::test_helpers::get_public_key(&crypto::test_helpers::generate_secret_key());
    let removed_pk =
        crypto::test_helpers::get_public_key(&crypto::test_helpers::generate_secret_key());

    let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
    let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);

    // One shared single-genesis control log over the superset of members, so every
    // branch's blob folds cleanly and `build_winner_blob`'s `union` collapses
    // to it (the divergence under test is data-plane membership, not the log).
    let superset = vec![admin.clone(), member(&kept_pk), member(&removed_pk)];
    let control_log = control::test_support::control_log(&superset, &vk_b64);
    let anchor = control::test_support::genesis_hash(&control_log);
    // Each member list pins the founder's identity as the control log does, as the
    // list of a written blob always does.
    let admin = TeamMember {
        signing_identity: control::fold::resolve(&control_log)
            .state
            .member(&admin.public_key)
            .unwrap()
            .signing_identity
            .clone(),
        ..admin
    };
    let decrypted_team = |members: Vec<TeamMember>, generation: u64| {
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
            members,
            rotation_generation: generation,
        };
        let snap = crdt::snapshot_from_payload(&payload).unwrap();
        let blob = envelope::create_team_blob(
            &payload.members,
            &snap,
            &auth(&signing_key, &control_log, generation.max(1)),
        )
        .unwrap();
        envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap()
    };

    // Winner A still lists `removed` (its own gen-1 removal was of someone else);
    // loser B removed `removed` (gen 1). Both removals must survive.
    let local = decrypted_team(
        vec![admin.clone(), member(&kept_pk), member(&removed_pk)],
        1,
    );
    let remote = decrypted_team(vec![admin.clone(), member(&kept_pk)], 1);

    let (blob, version) = build_winner_blob(&local, &remote)
        .unwrap()
        .expect("the remote removed a member the winner still lists");
    assert_eq!(version, 2, "max(1, 1) + 1");

    let reconciled = envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap();
    assert!(
        !reconciled
            .payload
            .members
            .iter()
            .any(|m| m.public_key == removed_pk),
        "the loser's removal is preserved (remove-wins), not silently undone"
    );
    assert_eq!(
        reconciled.payload.rotation_generation, 2,
        "the generation accumulates the recovered removal"
    );

    // No extra removal to apply → None (the caller keeps and re-pushes its blob).
    let symmetric = decrypted_team(vec![admin, member(&kept_pk), member(&removed_pk)], 1);
    assert!(
        build_winner_blob(&local, &symmetric).unwrap().is_none(),
        "no member missing from the remote → nothing to reconcile"
    );
}

/// Emissions and incidents are additive, immutable records (ADR 0023). When an
/// unmergeable shallow gap separates two devices, neither may lose the other's: a
/// dropped incident would let a compromised site publish again. The winner carries
/// the loser's records into its re-signed blob, and a loser holding records the
/// winner lacks re-signs them onto the winner's snapshot, as a descendant the
/// winner merges without meeting the gap again.
#[test]
fn unmergeable_reconciliation_carries_site_secret_records_both_ways() {
    use crate::domain::servers::deployment::secrets::{
        IncidentCoverage, IncidentKind, SecretEmission, SecretIncident,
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
    let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
    let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);
    let control_log = control::test_support::control_log(std::slice::from_ref(&admin), &vk_b64);
    let anchor = control::test_support::genesis_hash(&control_log);

    let site = "11111111-1111-4111-8111-111111111111";
    let emission: SecretEmission = serde_json::from_value(serde_json::json!({
        "id": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        "siteId": site,
        "value": "a".repeat(64),
        "teamGeneration": 0,
        "incidentIds": [],
        "parents": [],
    }))
    .unwrap();
    let incident = SecretIncident {
        id: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb".to_string(),
        coverage: IncidentCoverage::Site(site.to_string()),
        kind: IncidentKind::Disclosure,
    };
    let decrypted_team =
        |name: &str, emissions: Vec<SecretEmission>, incidents: Vec<SecretIncident>| {
            let payload = TeamPayload {
                deployment_sites: vec![],
                site_secret_emissions: emissions,
                site_secret_incidents: incidents,
                retired_integrations: Vec::new(),
                name: name.to_string(),
                description: None,
                topic_id: None,
                integrations: vec![],
                servers: vec![],
                members: vec![admin.clone()],
                rotation_generation: 0,
            };
            let snap = crdt::snapshot_from_payload(&payload).unwrap();
            let blob = envelope::create_team_blob(
                &payload.members,
                &snap,
                &auth(&signing_key, &control_log, 1),
            )
            .unwrap();
            envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap()
        };
    let winner = decrypted_team("winner", vec![], vec![]);
    let loser = decrypted_team("loser", vec![emission.clone()], vec![incident.clone()]);

    let (blob, _) = build_winner_blob(&winner, &loser)
        .unwrap()
        .expect("the loser holds site-secret records the winner lacks");
    let reconciled = envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap();
    assert_eq!(reconciled.payload.name, "winner");
    assert_eq!(
        reconciled.payload.site_secret_emissions,
        vec![emission.clone()]
    );
    assert_eq!(
        reconciled.payload.site_secret_incidents,
        vec![incident.clone()]
    );
    assert_eq!(
        reconciled.payload.rotation_generation, 0,
        "carrying immutable records revokes no member"
    );

    let (blob, _) = build_loser_blob(&loser, &winner)
        .unwrap()
        .expect("the loser keeps its site-secret records instead of adopting the winner");
    let carried = envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap();
    assert_eq!(carried.payload.name, "winner");
    assert_eq!(carried.payload.site_secret_emissions, vec![emission]);
    assert_eq!(carried.payload.site_secret_incidents, vec![incident]);
    assert!(
        matches!(
            crdt::compare(&winner.snapshot, &carried.snapshot).unwrap(),
            crdt::Causality::RemoteNewer
        ),
        "the carried blob descends from the winner"
    );
    assert!(
        build_loser_blob(&winner, &reconciled).unwrap().is_none(),
        "a loser holding nothing new adopts the winner verbatim"
    );
}
