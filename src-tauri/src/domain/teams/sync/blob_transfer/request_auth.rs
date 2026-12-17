use super::*;

/// The message a requester signs: the ALPN, the digest, the announced size as eight
/// big-endian bytes and the requesting endpoint. The QUIC handshake authenticates that
/// endpoint, so a signature relayed from any other connection no longer matches.
fn request_message(digest: &Digest, size: &[u8; 8], requester: &EndpointId) -> Vec<u8> {
    [
        TEAM_BLOB_ALPN,
        digest.as_slice(),
        size.as_slice(),
        requester.as_bytes().as_slice(),
    ]
    .concat()
}

/// The request `signer` sends from the `requester` endpoint for the `size`-byte blob
/// `digest`.
pub(super) fn signed_request(
    digest: &Digest,
    size: usize,
    signer: &SigningKey,
    requester: &EndpointId,
) -> [u8; REQUEST_BYTES] {
    let size = (size as u64).to_be_bytes();
    let mut request = [0u8; REQUEST_BYTES];
    request[..32].copy_from_slice(digest);
    request[32..40].copy_from_slice(&size);
    request[40..72].copy_from_slice(signer.verifying_key().as_bytes());
    request[72..].copy_from_slice(&crypto::sign(
        &request_message(digest, &size, requester),
        signer,
    ));
    request
}

/// The digest a request names, the size it announces and its signing identity, when that
/// identity signed them for the connection's authenticated `requester`.
pub(super) fn verify_request(
    request: &[u8; REQUEST_BYTES],
    requester: &EndpointId,
) -> Option<(Digest, usize, Signer)> {
    let digest: Digest = request[..32].try_into().ok()?;
    let size: [u8; 8] = request[32..40].try_into().ok()?;
    let signer: Signer = request[40..72].try_into().ok()?;
    let signature: [u8; 64] = request[72..].try_into().ok()?;
    let key = VerifyingKey::from_bytes(&signer).ok()?;
    if !crypto::verify_signature(
        &request_message(&digest, &size, requester),
        &signature,
        &key,
    ) {
        return None;
    }
    // A size this device cannot address is the length of no blob it holds.
    let size = usize::try_from(u64::from_be_bytes(size)).ok()?;
    Some((digest, size, signer))
}
