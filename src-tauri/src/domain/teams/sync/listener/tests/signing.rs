use super::*;

/// A merge is signed with the secret for the data key the unioned control log folds
/// to, held by whichever side established it, so the merged blob verifies for every
/// peer. If we hold neither matching key the merge errors (the frame is dropped, not
/// signed unverifiably).
#[test]
fn merge_signing_material_picks_the_side_holding_the_folded_data_key() {
    let mut local = decrypted(5, &[SELF_PK]);
    local.team_signing_key = Some("local-sk".to_string());
    local.team_verifying_key = "local-vk".to_string();

    let mut remote = decrypted(5, &[SELF_PK]);
    remote.team_signing_key = Some("remote-sk".to_string());
    remote.team_verifying_key = "remote-vk".to_string();

    // Merged data key == remote's, and we hold it → sign with remote's key.
    assert_eq!(
        merge_signing_material("remote-vk", &local, &remote).unwrap(),
        "remote-sk"
    );
    // Merged data key == local's → sign with local's key.
    assert_eq!(
        merge_signing_material("local-vk", &local, &remote).unwrap(),
        "local-sk"
    );

    // The merged data key matches a side whose key we don't hold → error.
    remote.team_signing_key = None;
    assert!(merge_signing_material("remote-vk", &local, &remote).is_err());
    // A data key matching neither side → error.
    assert!(merge_signing_material("nobody-vk", &local, &remote).is_err());
}

/// A minimal unprovisioned server carrying app-managed keypairs (placeholder
/// values the reconcile will regenerate).
fn unprovisioned_server(id: &str) -> crate::domain::teams::model::Server {
    use crate::domain::teams::model::{Server, ServerStatus};
    Server {
        id: id.to_string(),
        name: id.to_string(),
        provider: None,
        ip: "203.0.113.9".to_string(),
        status: ServerStatus::Created,
        provider_server_id: None,
        integration_id: None,
        provisioning_integration_id: None,
        provider_ssh_key_id: None,
        username: Some("root".to_string()),
        port: Some(22),
        sshd_port: 22,
        // A manual server (no provider): agent/password auth, never a stored
        // bootstrap key, so the merge-time reconcile regenerates its in-blob
        // keypairs AND settles it (nothing is deployed on a host to rotate over
        // the network, unlike a cloud server's bootstrap key, Phase D).
        password: Some("pw".to_string()),
        sudo_password: None,
        initial_private_key: None,
        initial_agent_public_key: None,
        host_access: HostAccess::Initial,
        managed_username: None,
        managed_private_key: Some("MPRIV".to_string()),
        managed_public_key: Some("MPUB".to_string()),
        admin_private_key: Some("APRIV".to_string()),
        admin_public_key: Some("APUB".to_string()),
        tunnel: None,
        dns_providers: vec![],
        rotated_generation: 0,
        rotation_in_progress: false,
        rotation_error: None,
        previous_initial_public: None,
        previous_managed_public: None,
        previous_admin_public: None,
        rotation: None,
        created_at: "2025-01-01T00:00:00Z".to_string(),
    }
}

/// END-TO-END of the concurrent-add-during-removal fix through the real signed
/// merge path: [`build_merged_blob`] merges an admin's removal-opened window
/// (no server X) with a concurrently-added unprovisioned server X, and the
/// resulting **signed, decryptable** blob has X's exposed keys regenerated and
/// X marked `Done`. Proves the merge-time reconcile is wired and its mutated
/// payload is correctly folded back into the signed snapshot.
#[test]
fn build_merged_blob_reconciles_a_concurrently_added_server() {
    use crate::domain::teams::crdt;

    // An admin member whose age key decrypts the blob and unwraps the signing key.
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
    let base = crdt::snapshot_from_payload(&base_payload).unwrap();

    // Local branch: a removal advanced the rotation generation (X not visible).
    let mut local_payload = crdt::hydrate(&base).unwrap();
    local_payload.rotation_generation += 1;
    let local_snap = crdt::apply_onto(&base, &local_payload).unwrap();

    // Remote branch (offline admin): added an unprovisioned server X.
    let mut remote_payload = crdt::hydrate(&base).unwrap();
    remote_payload.servers.push(unprovisioned_server("X"));
    let exposed_admin_key = remote_payload.servers[0].admin_private_key.clone();
    let remote_snap = crdt::apply_onto(&base, &remote_payload).unwrap();

    // Both branches share the same single-genesis control log (same member set),
    // so the merge's `union` collapses to it and the merged blob folds cleanly.
    let control_log = control::test_support::control_log(&base_payload.members, &vk_b64);
    let anchor = control::test_support::genesis_hash(&control_log);
    let make_blob = |members: &[TeamMember], snap: &[u8]| {
        envelope::create_team_blob(members, snap, &auth(&signing_key, &control_log, 2)).unwrap()
    };
    let local_blob = make_blob(&local_payload.members, &local_snap);
    let remote_blob = make_blob(&remote_payload.members, &remote_snap);

    let local_dt = envelope::decrypt_team_blob(&local_blob, &member_secret, &anchor).unwrap();
    let remote_dt = envelope::decrypt_team_blob(&remote_blob, &member_secret, &anchor).unwrap();

    let (merged_blob, version) = build_merged_blob(&local_dt, &remote_dt)
        .unwrap()
        .expect("non-shallow histories merge completely");
    assert_eq!(version, 3, "merge version is max(local, remote) + 1");

    let merged = envelope::decrypt_team_blob(&merged_blob, &member_secret, &anchor).unwrap();
    assert_eq!(
        merged.payload.servers.len(),
        1,
        "X survives the signed merge"
    );
    let x = &merged.payload.servers[0];
    assert!(
        !x.is_exposed(merged.payload.rotation_generation),
        "X is caught up with the generation after the merge-time reconcile"
    );
    assert!(
        x.admin_private_key.as_deref() != exposed_admin_key.as_deref(),
        "the exposed admin key is no longer in the blob"
    );
}
