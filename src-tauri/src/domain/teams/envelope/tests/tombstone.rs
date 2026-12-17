use super::*;

#[test]
fn tombstone_decryptable_only_by_removed_member_and_omits_them() {
    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);
    let removed_secret = crypto::test_helpers::generate_secret_key();
    let removed_pubkey = crypto::test_helpers::get_public_key(&removed_secret);
    let outsider_secret = crypto::test_helpers::generate_secret_key();

    let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
    let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);

    // Post-removal members: only the admin remains.
    let members = vec![make_member(&admin_pubkey, "Admin", TeamRole::Admin)];
    let control_log = control::test_support::control_log(&members, &vk_b64);
    let anchor = control::test_support::genesis_hash(&control_log);

    let tombstone = create_tombstone_blob(
        &removed_pubkey,
        &members,
        "Team",
        &auth(&signing_key, &control_log, 2),
    )
    .unwrap();

    // The removed member can decrypt + verify and observes itself absent from the
    // fold (the authenticated eviction signal).
    let decrypted = decrypt_team_blob(&tombstone, &removed_secret, &anchor).unwrap();
    assert_eq!(decrypted.version, 2);
    assert!(
        !decrypted.is_member,
        "the removed member is absent from the fold"
    );
    assert!(!decrypted.is_admin);
    assert!(
        !decrypted
            .payload
            .members
            .iter()
            .any(|m| m.public_key == removed_pubkey)
    );
    assert!(decrypted.payload.integrations.is_empty());
    assert!(decrypted.payload.servers.is_empty());
    assert!(decrypted.team_signing_key.is_none());
    assert!(decrypted.payload.deployment_sites.is_empty());
    assert!(decrypted.payload.site_secret_emissions.is_empty());
    assert!(decrypted.payload.site_secret_incidents.is_empty());
    assert!(decrypted.payload.retired_integrations.is_empty());
    assert!(
        open_inner(&tombstone, &removed_secret)
            .admin_envelope
            .is_empty()
    );

    // A non-recipient cannot decrypt the tombstone (it leaks no team data).
    assert!(decrypt_team_blob(&tombstone, &outsider_secret, &anchor).is_err());
}

#[test]
fn tombstone_requires_the_matching_genesis_anchor() {
    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);
    let removed_secret = crypto::test_helpers::generate_secret_key();
    let removed_pubkey = crypto::test_helpers::get_public_key(&removed_secret);

    let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
    let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);
    let members = vec![make_member(&admin_pubkey, "Admin", TeamRole::Admin)];
    let control_log = control::test_support::control_log(&members, &vk_b64);

    let tombstone = create_tombstone_blob(
        &removed_pubkey,
        &members,
        "Team",
        &auth(&signing_key, &control_log, 2),
    )
    .unwrap();

    // A different pinned genesis fails the anchor check.
    assert!(decrypt_team_blob(&tombstone, &removed_secret, &"ab".repeat(32)).is_err());
}
