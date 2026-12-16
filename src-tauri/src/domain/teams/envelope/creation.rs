use super::*;

/// Serializes `inner`, AGE-encrypts it for `recipients`, pads to the fixed
/// 4096-byte step, and wraps it in the outer `team.fadogen` file format. The single
/// source of truth for the padding/encoding invariants that [`decrypt_team_blob`]
/// mirrors on the way back, shared by the team-blob and tombstone producers.
fn seal_inner(inner: &TeamBlobInner, recipients: &[&str]) -> Result<String> {
    let inner_bytes = serde_json::to_vec(inner)
        .map_err(|e| TeamError::Crypto(format!("Failed to serialize inner: {e}")))?;
    let outer_encrypted = crypto::encrypt_for_recipients(&inner_bytes, recipients)?;
    let padded = crypto::pad_to_step(&outer_encrypted, 4096);
    let blob_file = TeamBlobFile {
        data: BASE64.encode(&padded),
    };
    serde_json::to_string_pretty(&blob_file)
        .map_err(|e| TeamError::Crypto(format!("Failed to serialize blob file: {e}")))
}

fn sign_and_seal(
    authority: &BlobAuthority,
    snapshot: &[u8],
    admin_envelope: String,
    recipients: &[&str],
) -> Result<String> {
    let signed_data = signed_message(
        authority.version,
        &admin_envelope,
        authority.control_log,
        snapshot,
    )?;
    let signature = crypto::sign(&signed_data, authority.signing_key);

    let inner = TeamBlobInner {
        signature: BASE64.encode(signature),
        version: authority.version,
        control_log: authority.control_log.to_vec(),
        raw_payload: BASE64.encode(snapshot),
        admin_envelope,
    };

    seal_inner(&inner, recipients)
}

/// Creates a complete team blob file (outer AGE envelope).
///
/// `snapshot` is the Loro snapshot of the payload (built by [`crdt`]); it is
/// signed (together with the integrity-critical envelope fields, see [`signed_message`])
/// and stored as `raw_payload`. `members` selects the AGE recipients and must match the
/// membership encoded in `snapshot` and in the `authority.control_log` fold. `authority`
/// bundles the signing key (the current data key), control log, and version.
pub fn create_team_blob(
    members: &[TeamMember],
    snapshot: &[u8],
    authority: &BlobAuthority,
) -> Result<String> {
    let admin_pubkeys: Vec<&str> = members
        .iter()
        .filter(|m| m.role == TeamRole::Admin)
        .map(|m| m.public_key.as_str())
        .collect();

    if admin_pubkeys.is_empty() {
        return Err(TeamError::Crypto("At least one admin is required".into()));
    }

    let admin_envelope_bytes =
        crypto::encrypt_for_recipients(&authority.signing_key.to_bytes(), &admin_pubkeys)?;
    let admin_envelope = BASE64.encode(&admin_envelope_bytes);

    let all_pubkeys: Vec<&str> = members.iter().map(|m| m.public_key.as_str()).collect();
    sign_and_seal(authority, snapshot, admin_envelope, &all_pubkeys)
}

/// Builds a one-shot "tombstone" blob addressed to a removed member.
///
/// Unlike [`create_team_blob`], the outer AGE envelope is encrypted ONLY for the
/// removed member (not the whole member list), and the payload carries no team
/// secrets, just the post-removal member list, which no longer contains the
/// removed member. Signed by the current data key and carrying the post-removal
/// control log (which includes the `RemoveMember`), it lets the removed member
/// authenticate their own eviction (decrypt + verify, then observe their absence from
/// the folded members) without gaining access to data they may no longer see.
pub fn create_tombstone_blob(
    removed_member_pubkey: &str,
    members: &[TeamMember],
    team_name: &str,
    authority: &BlobAuthority,
) -> Result<String> {
    let payload = TeamPayload {
        deployment_sites: vec![],
        site_secret_emissions: vec![],
        site_secret_incidents: vec![],
        retired_integrations: vec![],
        name: team_name.to_string(),
        description: None,
        topic_id: None,
        integrations: Vec::new(),
        servers: Vec::new(),
        members: members.to_vec(),
        rotation_generation: 0,
    };

    let snapshot = crdt::snapshot_from_payload(&payload)?;
    // The removed member is not an admin: there is no signing key to share.
    sign_and_seal(
        authority,
        &snapshot,
        String::new(),
        &[removed_member_pubkey],
    )
}
