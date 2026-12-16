use super::*;

/// A blob provider that records the digest of every request, then answers nothing: at
/// once, or never when it stalls.
#[derive(Debug, Clone, Default)]
pub(super) struct RecordingProvider {
    requested: Arc<std::sync::Mutex<Vec<String>>>,
    stalls: bool,
}

impl RecordingProvider {
    pub(super) fn stalling() -> Self {
        Self {
            stalls: true,
            ..Self::default()
        }
    }

    /// The SHA-256 hex digests requested so far.
    pub(super) fn requested(&self) -> Vec<String> {
        self.requested.lock().unwrap().clone()
    }
}

impl ProtocolHandler for RecordingProvider {
    async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
        let Ok((mut send, mut recv)) = connection.accept_bi().await else {
            return Ok(());
        };
        let mut request = [0u8; blob_transfer::REQUEST_BYTES];
        if recv.read_exact(&mut request).await.is_ok() {
            self.requested
                .lock()
                .unwrap()
                .push(hex::encode(&request[..32]));
            if !self.stalls {
                let _ = send.finish();
            }
        }
        // Held until the requester reads the empty answer or gives up.
        let _ = connection.closed().await;
        Ok(())
    }
}

/// Closes every team blob connection, counting it, while `available` is unset, and
/// serves through `inner` otherwise.
#[derive(Debug)]
pub(super) struct Unavailable<H> {
    pub(super) inner: H,
    pub(super) available: Arc<AtomicBool>,
    pub(super) refused: Arc<AtomicUsize>,
}

impl<H: ProtocolHandler> ProtocolHandler for Unavailable<H> {
    async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
        if self.available.load(Ordering::Relaxed) {
            return self.inner.accept(connection).await;
        }
        self.refused.fetch_add(1, Ordering::Relaxed);
        connection.close(0u32.into(), b"unavailable");
        Ok(())
    }
}

/// A device answering team blob requests through `handler`, which `lookups` resolve.
pub(super) async fn blob_provider(
    handler: impl ProtocolHandler,
    lookups: &[&MemoryLookup],
) -> Router {
    let (endpoint, _) = loopback_endpoint().await;
    for lookup in lookups {
        lookup.add_endpoint_info(endpoint.addr());
    }
    Router::builder(endpoint)
        .accept(blob_transfer::TEAM_BLOB_ALPN, handler)
        .spawn()
}

/// Answers team blob requests through `inner`, counting the connections it takes.
#[derive(Debug)]
pub(super) struct Counting<H> {
    pub(super) inner: H,
    pub(super) connections: Arc<AtomicUsize>,
}

impl<H: ProtocolHandler> ProtocolHandler for Counting<H> {
    async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
        self.connections.fetch_add(1, Ordering::Relaxed);
        self.inner.accept(connection).await
    }
}
