use super::*;

/// Fetches the `size`-byte blob whose SHA-256 hex digest is `blob_hash` from `provider`,
/// signing the request as `signer`, and checks the received bytes against that digest. A
/// blob larger than peers fetch is refused before any connection, and [`request`] bounds
/// how long the answer may take.
pub async fn fetch(
    endpoint: &Endpoint,
    signer: &SigningKey,
    provider: EndpointId,
    blob_hash: &str,
    size: usize,
) -> Result<String> {
    fetch_within(FETCH_TIMEOUT, endpoint, signer, provider, blob_hash, size).await
}

/// [`fetch`], with `grace` in place of [`FETCH_TIMEOUT`].
pub(super) async fn fetch_within(
    grace: Duration,
    endpoint: &Endpoint,
    signer: &SigningKey,
    provider: EndpointId,
    blob_hash: &str,
    size: usize,
) -> Result<String> {
    let digest: Digest = hex::decode(blob_hash)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| TeamError::Sync(format!("Invalid blob digest {blob_hash}")))?;
    if !peers_fetch(size) {
        return Err(TeamError::Sync(format!(
            "Blob {blob_hash} is announced at {size} bytes, above the {MAX_TEAM_BLOB_BYTES} bytes peers fetch"
        )));
    }
    let bytes = request(grace, endpoint, signer, provider, &digest, size).await?;
    if bytes.is_empty() {
        return Err(TeamError::Sync(format!(
            "{provider} does not hold blob {blob_hash}"
        )));
    }
    if crypto::sha256(&bytes) != digest {
        return Err(TeamError::Sync(format!(
            "Blob from {provider} does not match its digest"
        )));
    }
    String::from_utf8(bytes)
        .map_err(|e| TeamError::Sync(format!("Blob from {provider} is not UTF-8: {e}")))
}

/// Requests `digest` under its announced `size` from `provider`, and reads at most `size`
/// bytes of the answer. The request gets `grace` to connect and get an answer going, then
/// every byte received buys the time it takes at the least transfer rate. A provider that
/// sends nothing is thus dropped once `grace` ends, whatever size was announced, while a
/// slow transfer of a large blob still completes.
async fn request(
    grace: Duration,
    endpoint: &Endpoint,
    signer: &SigningKey,
    provider: EndpointId,
    digest: &Digest,
    size: usize,
) -> Result<Vec<u8>> {
    let started = tokio::time::Instant::now();
    let timed_out = || TeamError::Sync(format!("Timed out fetching blob from {provider}"));
    let (connection, mut recv) = tokio::time::timeout(grace, async {
        let connection = endpoint
            .connect(provider, TEAM_BLOB_ALPN)
            .await
            .map_err(|e| TeamError::Sync(format!("Failed to connect to {provider}: {e}")))?;
        let (mut send, recv) = connection
            .open_bi()
            .await
            .map_err(|e| TeamError::Sync(format!("Failed to open a stream to {provider}: {e}")))?;
        send.write_all(&signed_request(digest, size, signer, &endpoint.id()))
            .await
            .map_err(|e| {
                TeamError::Sync(format!("Failed to request a blob from {provider}: {e}"))
            })?;
        send.finish().map_err(|e| {
            TeamError::Sync(format!("Failed to request a blob from {provider}: {e}"))
        })?;
        Ok::<_, TeamError>((connection, recv))
    })
    .await
    .map_err(|_| timed_out())??;
    let mut bytes = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let due = started + grace + transfer_time(bytes.len());
        let read = match tokio::time::timeout_at(due, recv.read(&mut chunk))
            .await
            .map_err(|_| timed_out())?
        {
            Ok(read) => read,
            // The serving device refuses a request by closing with this code alone.
            Err(ReadError::ConnectionLost(ConnectionError::ApplicationClosed(close)))
                if close.error_code == NOT_HELD && bytes.is_empty() =>
            {
                return Ok(Vec::new());
            }
            Err(e) => {
                return Err(TeamError::Sync(format!(
                    "Failed to read the blob from {provider}: {e}"
                )));
            }
        };
        let Some(read) = read else {
            break;
        };
        if bytes.len() + read > size {
            return Err(TeamError::Sync(format!(
                "{provider} sent more than the {size} bytes announced"
            )));
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    connection.close(RESPONSE_READ, b"response read");
    Ok(bytes)
}
