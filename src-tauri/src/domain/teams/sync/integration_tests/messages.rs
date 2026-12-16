use super::*;

/// The announcement of a 1 024-byte `blob_hash`, served by `provider`, that `signer` sends
/// for `team`.
pub(super) fn announcement(
    team: &str,
    signer: &SigningKey,
    version: u64,
    blob_hash: &str,
    provider: iroh::EndpointId,
) -> bytes::Bytes {
    announcement_of_size(team, signer, version, blob_hash, 1_024, provider)
}

/// The announcement of a `size`-byte `blob_hash`, served by `provider`, that `signer` sends
/// for `team`.
pub(super) fn announcement_of_size(
    team: &str,
    signer: &SigningKey,
    version: u64,
    blob_hash: &str,
    size: usize,
    provider: iroh::EndpointId,
) -> bytes::Bytes {
    let blob = protocol::AnnouncedBlob {
        version,
        blob_hash: blob_hash.to_string(),
        size,
    };
    let announcement =
        protocol::SyncMessage::announce(team, next_sequence(), blob, provider, None, signer);
    serde_json::to_vec(&announcement).unwrap().into()
}

/// An announcement that claims `claimed`'s identity for `team`, signed by another key.
pub(super) fn forged_announcement(
    team: &str,
    claimed: &SigningKey,
    blob_hash: &str,
    provider: iroh::EndpointId,
) -> bytes::Bytes {
    let blob = protocol::AnnouncedBlob {
        version: 1_000,
        blob_hash: blob_hash.to_string(),
        size: 1_024,
    };
    let mut forged = protocol::SyncMessage::announce(
        team,
        next_sequence(),
        blob,
        provider,
        None,
        &SigningKey::from_bytes(&[0xee; 32]),
    );
    forged.signer = crypto::verifying_key_to_base64(&claimed.verifying_key());
    serde_json::to_vec(&forged).unwrap().into()
}

/// A sequence above every one handed out before in this test process, as the next
/// announcement of a provider carries.
pub(super) fn next_sequence() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}
