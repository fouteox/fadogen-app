use super::*;

impl fmt::Debug for BlobServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BlobServer").finish_non_exhaustive()
    }
}

impl ProtocolHandler for BlobServer {
    async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
        let result = serve(self, &connection).await;
        if let Err(e) = &result {
            log::debug!(
                "[Sync] Team blob request from {} failed: {e}",
                connection.remote_id()
            );
        }
        result.map_err(AcceptError::from_boxed)
    }
}

/// Outcome of serving one request, whose error is only logged.
type Served<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

async fn serve(server: &BlobServer, connection: &Connection) -> Served<()> {
    // A peer that never completes its request, or never reads the response, would
    // otherwise hold this task and its connection for as long as it keeps them alive.
    // The request gets the server's deadline, and the response gets it again plus the
    // time its size takes at the least transfer rate.
    let Ok(requested) =
        tokio::time::timeout(server.deadline, receive_request(server, connection)).await
    else {
        connection.close(REQUEST_TIMED_OUT, b"request timed out");
        return Err("team blob request timed out".into());
    };
    let (mut send, granted) = requested?;
    // A refusal is an empty answer, then the close code once the peer acknowledged it or after
    // a short wait, so that a peer keeping the connection open holds nothing here for long,
    // while a lost close still leaves it the answer.
    let Some(blob) = granted else {
        let _ = send.finish();
        let _ = tokio::time::timeout(REFUSAL_WAIT, send.stopped()).await;
        connection.close(NOT_HELD, b"not held");
        return Ok(());
    };
    let deadline = server.deadline + transfer_time(blob.len());
    let Ok(written) = tokio::time::timeout(deadline, write_response(&mut send, &blob)).await else {
        connection.close(REQUEST_TIMED_OUT, b"response timed out");
        return Err("team blob response timed out".into());
    };
    written?;
    // The peer closes the connection once it has read the whole response; returning
    // earlier would drop the connection with the response still in flight.
    let _ = tokio::time::timeout(SERVE_LINGER, connection.closed()).await;
    Ok(())
}

/// Reads a signed request, then returns the stream to answer on and the blob its signer
/// may fetch, if any.
async fn receive_request(
    server: &BlobServer,
    connection: &Connection,
) -> Served<(SendStream, Option<Arc<str>>)> {
    let (send, mut recv) = connection.accept_bi().await?;
    let mut request = [0u8; REQUEST_BYTES];
    recv.read_exact(&mut request).await?;
    // Verified before any lookup, so a forged or relayed request reads nothing.
    let granted = match verify_request(&request, &connection.remote_id()) {
        Some((digest, size, signer)) => server.grant(&digest, size, signer).await?,
        None => None,
    };
    Ok((send, granted))
}

/// Writes the granted blob, then finishes the stream.
async fn write_response(send: &mut SendStream, blob: &str) -> Served<()> {
    send.write_all(blob.as_bytes()).await?;
    send.finish()?;
    Ok(())
}
