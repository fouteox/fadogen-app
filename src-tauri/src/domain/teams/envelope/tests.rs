use super::*;

mod authority;
mod rotation;
mod signatures;
mod tombstone;
use crate::domain::teams::control;

fn make_test_payload(admin_pubkey: &str, member_pubkey: &str) -> (TeamPayload, Vec<TeamMember>) {
    let members = vec![
        make_member(admin_pubkey, "Admin User", TeamRole::Admin),
        make_member(member_pubkey, "Regular Member", TeamRole::Member),
    ];

    let payload = TeamPayload {
        deployment_sites: vec![],
        site_secret_emissions: vec![],
        site_secret_incidents: vec![],
        retired_integrations: vec![],
        name: "Test Team".to_string(),
        description: Some("A test team".to_string()),
        topic_id: None,
        integrations: vec![],
        servers: vec![],
        members: members.clone(),
        rotation_generation: 0,
    };

    (payload, members)
}

fn make_member(pubkey: &str, name: &str, role: TeamRole) -> TeamMember {
    TeamMember {
        public_key: pubkey.to_string(),
        name: name.to_string(),
        role,
        added_at: "2025-01-01T00:00:00Z".to_string(),
        signing_identity: format!("id-{pubkey}"),
    }
}

/// Builds the signed Loro snapshot for a payload, the representation that
/// `create_team_blob` now signs in place of raw JSON.
fn snap(payload: &TeamPayload) -> Vec<u8> {
    crdt::snapshot_from_payload(payload).unwrap()
}

/// Bundles the signing key + control log into a [`BlobAuthority`]. The fold of the
/// control log is the sole authority (data key, roles, members), so every blob these
/// tests decrypt carries a realistic one built by [`control::test_support::control_log`].
fn auth<'a>(
    signing_key: &'a ed25519_dalek::SigningKey,
    control_log: &'a [ControlOp],
    version: u64,
) -> BlobAuthority<'a> {
    BlobAuthority {
        signing_key,
        control_log,
        version,
    }
}

/// Builds a standard team blob signed by `sk` whose control log folds to `sk`'s
/// verifying key (the data-key invariant the write path maintains), and returns it
/// with its genesis anchor, the `(blob, trusted_genesis)` pair decrypt needs.
fn team_blob(
    members: &[TeamMember],
    payload: &TeamPayload,
    sk: &ed25519_dalek::SigningKey,
    version: u64,
) -> (String, String) {
    let vk_b64 = crypto::verifying_key_to_base64(&sk.verifying_key());
    let log = control::test_support::control_log(members, &vk_b64);
    let anchor = control::test_support::genesis_hash(&log);
    let blob = create_team_blob(members, &snap(payload), &auth(sk, &log, version)).unwrap();
    (blob, anchor)
}

/// Opens a blob's outer AGE envelope and returns the raw inner structure, so
/// a test can tamper with a field that rides outside the payload snapshot.
fn open_inner(blob: &str, secret_key: &str) -> TeamBlobInner {
    let blob_file: TeamBlobFile = serde_json::from_str(blob).unwrap();
    let padded = BASE64.decode(&blob_file.data).unwrap();
    let outer = crypto::unpad_from_step(&padded).unwrap();
    let inner_bytes = crypto::decrypt(&outer, secret_key).unwrap();
    serde_json::from_slice(&inner_bytes).unwrap()
}

/// Re-seals a (possibly tampered) inner structure into a blob for `recipients`
///, i.e. what an attacker who can read the outer envelope would produce.
fn reseal(inner: &TeamBlobInner, recipients: &[&str]) -> String {
    let inner_bytes = serde_json::to_vec(inner).unwrap();
    let outer = crypto::encrypt_for_recipients(&inner_bytes, recipients).unwrap();
    let padded = crypto::pad_to_step(&outer, 4096);
    serde_json::to_string(&TeamBlobFile {
        data: BASE64.encode(&padded),
    })
    .unwrap()
}

#[test]
fn test_create_and_decrypt_team_blob() {
    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);

    let member_secret = crypto::test_helpers::generate_secret_key();
    let member_pubkey = crypto::test_helpers::get_public_key(&member_secret);

    let (signing_key, _) = crypto::generate_signing_keypair().unwrap();
    let (payload, members) = make_test_payload(&admin_pubkey, &member_pubkey);
    let (blob, anchor) = team_blob(&members, &payload, &signing_key, 1);

    // Admin can decrypt and gets signing key
    let admin_result = decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap();
    assert_eq!(admin_result.payload.name, "Test Team");
    assert!(admin_result.is_admin);
    assert!(admin_result.is_member);
    assert!(admin_result.team_signing_key.is_some());
    assert_eq!(admin_result.version, 1);

    // Member can decrypt but doesn't get signing key
    let member_result = decrypt_team_blob(&blob, &member_secret, &anchor).unwrap();
    assert_eq!(member_result.payload.name, "Test Team");
    assert!(!member_result.is_admin);
    assert!(member_result.is_member);
    assert!(member_result.team_signing_key.is_none());
    assert_eq!(member_result.version, 1);

    // Random key cannot decrypt
    let random_secret = crypto::test_helpers::generate_secret_key();
    assert!(decrypt_team_blob(&blob, &random_secret, &anchor).is_err());
}

/// The genesis anchor is the mandatory TOFU root: a blob whose genesis matches the
/// pinned hash verifies; any other pinned hash is rejected (a re-rooted control
/// plane). This is the control-plane successor of the old key-chain anchor.
#[test]
fn decrypt_requires_the_matching_genesis_anchor() {
    let admin_secret = crypto::test_helpers::generate_secret_key();
    let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);

    let (signing_key, _) = crypto::generate_signing_keypair().unwrap();
    let members = vec![make_member(&admin_pubkey, "Admin", TeamRole::Admin)];
    let payload = TeamPayload {
        deployment_sites: vec![],
        site_secret_emissions: vec![],
        site_secret_incidents: vec![],
        retired_integrations: vec![],
        name: "Signed Team".to_string(),
        description: None,
        topic_id: None,
        integrations: vec![],
        servers: vec![],
        members: members.clone(),
        rotation_generation: 0,
    };
    let (blob, anchor) = team_blob(&members, &payload, &signing_key, 1);

    // Matching genesis anchor → succeeds.
    assert!(decrypt_team_blob(&blob, &admin_secret, &anchor).is_ok());

    // Any other pinned genesis → rejected (a forged re-root).
    let wrong_anchor = "ab".repeat(32);
    assert!(matches!(
        decrypt_team_blob(&blob, &admin_secret, &wrong_anchor),
        Err(TeamError::SignatureInvalid(_))
    ));
}
