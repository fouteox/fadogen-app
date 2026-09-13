//! Point-to-point transfer of the team blobs announced over gossip (ADR 0024).
//!
//! One gossip frame cannot carry a grown team blob, so the team topic only announces a
//! blob's version and SHA-256 digest ([`SyncMessage`]) and each peer fetches the blob
//! from a device holding it over [`TEAM_BLOB_ALPN`]. The request is the 32-byte digest,
//! the response is the blob, or nothing when that device does not hold it. Fetched
//! bytes must match the digest, then the listener authenticates the blob like any other.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::{Endpoint, EndpointId};
use iroh_gossip::api::GossipSender;
use sqlx::SqlitePool;

use super::protocol::{
    MAX_TEAM_BLOB_BYTES, SyncMessage, TEAM_BLOB_GROWTH_BUDGET_BYTES, ensure_fits_one_frame,
    peers_fetch,
};
use crate::domain::teams::crypto;
use crate::domain::teams::error::{Result, TeamError};
use crate::domain::teams::repository::TeamRepository;

pub const TEAM_BLOB_ALPN: &[u8] = b"fadogen/team-blob/1";

/// Bound on one fetch, connection included, and on the serving side's answer to it.
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a served connection waits for the peer to close it after the response.
const SERVE_LINGER: Duration = Duration::from_secs(10);

/// Most recent published blobs kept for serving. A persisted team blob is served even
/// once evicted from here; what the cache alone keeps is a blob that is never
/// persisted, a removed member's tombstone above all.
const PUBLISHED_CAPACITY: usize = 16;

/// Byte bound on the published blobs kept, the most recent one always included.
const PUBLISHED_MAX_BYTES: usize = 4 * MAX_TEAM_BLOB_BYTES;

/// Blob bytes this device answers with per [`RESPONSE_WINDOW`], across every peer. A
/// peer holding a digest could otherwise make it stream the whole blob again and
/// again; four full-size blobs a minute still serves every realistic team.
const RESPONSE_BUDGET_BYTES: usize = 4 * MAX_TEAM_BLOB_BYTES;

/// Blob bytes one peer gets per [`RESPONSE_WINDOW`], a quarter of the whole budget, so
/// that a single peer cannot spend what the others need.
const PEER_RESPONSE_BUDGET_BYTES: usize = RESPONSE_BUDGET_BYTES / 4;

/// Window over which the response budgets are spent.
const RESPONSE_WINDOW: Duration = Duration::from_secs(60);

/// Response bytes answered within the current window, in total and per peer.
struct ResponseBudget {
    total: usize,
    per_peer: usize,
    started: Instant,
    spent: usize,
    spent_by_peer: HashMap<EndpointId, usize>,
}

impl ResponseBudget {
    fn new(total: usize, per_peer: usize) -> Self {
        Self {
            total,
            per_peer,
            started: Instant::now(),
            spent: 0,
            spent_by_peer: HashMap::new(),
        }
    }

    /// Spends `len` bytes of the current window for `peer`, or refuses when they
    /// exceed the peer's share or what remains of the whole budget.
    fn take(&mut self, peer: EndpointId, len: usize) -> bool {
        if self.started.elapsed() >= RESPONSE_WINDOW {
            self.started = Instant::now();
            self.spent = 0;
            self.spent_by_peer.clear();
        }
        let spent_by_peer = self.spent_by_peer.entry(peer).or_default();
        if self.spent + len > self.total || *spent_by_peer + len > self.per_peer {
            return false;
        }
        *spent_by_peer += len;
        self.spent += len;
        true
    }
}

type Digest = [u8; 32];

/// Published blobs with their digests, oldest first.
type Published = VecDeque<(Digest, Arc<str>)>;

/// Team blobs this device announced recently, served by digest.
#[derive(Clone, Default)]
pub struct PublishedBlobs(Arc<parking_lot::Mutex<Published>>);

impl PublishedBlobs {
    /// Keeps `blob` servable as the most recent entry and returns its SHA-256 hex digest.
    pub fn insert(&self, blob: &str) -> String {
        let digest = crypto::sha256(blob.as_bytes());
        let mut blobs = self.0.lock();
        blobs.retain(|(held, _)| *held != digest);
        blobs.push_back((digest, Arc::from(blob)));
        while blobs.len() > PUBLISHED_CAPACITY
            || (blobs.len() > 1
                && blobs.iter().map(|(_, blob)| blob.len()).sum::<usize>() > PUBLISHED_MAX_BYTES)
        {
            blobs.pop_front();
        }
        hex::encode(digest)
    }

    fn get(&self, digest: &Digest) -> Option<Arc<str>> {
        self.0
            .lock()
            .iter()
            .find(|(held, _)| held == digest)
            .map(|(_, blob)| Arc::clone(blob))
    }
}

/// Announces a team blob on its topic once this device serves it. A gossip send only
/// queues the message, so this is safe under the team blob lock; peers fetch the blob
/// outside theirs. A blob larger than peers fetch is refused before anything is served
/// or announced: no peer could apply it, and the caller must report that instead.
pub async fn publish(
    sender: &GossipSender,
    published: &PublishedBlobs,
    provider: EndpointId,
    blob: &str,
    version: u64,
) -> Result<()> {
    if !peers_fetch(blob.len()) {
        return Err(TeamError::Sync(format!(
            "Team blob v{version} is {} bytes, above the {MAX_TEAM_BLOB_BYTES} bytes peers fetch",
            blob.len()
        )));
    }
    if blob.len() > TEAM_BLOB_GROWTH_BUDGET_BYTES {
        log::warn!(
            "[Sync] Team blob v{version} is {} bytes, past the {TEAM_BLOB_GROWTH_BUDGET_BYTES} bytes growth budget",
            blob.len()
        );
    }
    let announcement = SyncMessage::announce(version, published.insert(blob), provider);
    let wire = serde_json::to_vec(&announcement)
        .map_err(|e| TeamError::Sync(format!("Failed to serialize: {e}")))?;
    // iroh-gossip queues a message too large for one frame, then silently stops sending
    // to every neighbor, as iroh-gossip#131 reports. Such a message fails here instead.
    ensure_fits_one_frame(&wire)?;
    sender
        .broadcast(Bytes::from(wire))
        .await
        .map_err(|e| TeamError::Sync(format!("Broadcast failed: {e}")))
}

/// Serves team blobs by digest over [`TEAM_BLOB_ALPN`]: a recently published blob, or
/// the persisted blob of any team, found through the digest index so that an unknown
/// digest costs one index lookup. A digest grants nothing a team topic subscriber
/// does not already receive, and the blob stays encrypted end to end.
pub struct BlobServer {
    published: PublishedBlobs,
    pool: SqlitePool,
    /// Bound on answering one request, from stream acceptance to the last response byte.
    deadline: Duration,
    /// Blob bytes answered within the current window, in total and per peer.
    budget: parking_lot::Mutex<ResponseBudget>,
}

impl BlobServer {
    pub fn new(published: PublishedBlobs, pool: SqlitePool) -> Self {
        Self {
            published,
            pool,
            deadline: FETCH_TIMEOUT,
            budget: parking_lot::Mutex::new(ResponseBudget::new(
                RESPONSE_BUDGET_BYTES,
                PEER_RESPONSE_BUDGET_BYTES,
            )),
        }
    }

    /// Replaces the response budgets, so that a test sees responses stop once spent.
    #[cfg(test)]
    fn with_response_budget(mut self, total: usize, per_peer: usize) -> Self {
        self.budget = parking_lot::Mutex::new(ResponseBudget::new(total, per_peer));
        self
    }

    /// Replaces the request deadline, so that a test sees a stalled request dropped.
    #[cfg(test)]
    fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    async fn lookup(&self, digest: &Digest) -> Result<Option<Arc<str>>> {
        if let Some(blob) = self.published.get(digest) {
            return Ok(Some(blob));
        }
        Ok(TeamRepository::new(self.pool.clone())
            .get_blob_by_hash(&hex::encode(digest))
            .await?
            .map(Arc::from))
    }
}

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

async fn serve(
    server: &BlobServer,
    connection: &Connection,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // A peer that never completes its request, or never reads the response, would
    // otherwise hold this task and its connection for as long as it keeps them alive.
    let Ok(answered) = tokio::time::timeout(server.deadline, respond(server, connection)).await
    else {
        connection.close(1u32.into(), b"request timed out");
        return Err("team blob request timed out".into());
    };
    answered?;
    // The peer closes the connection once it has read the whole response; returning
    // earlier would drop the connection with the response still in flight.
    let _ = tokio::time::timeout(SERVE_LINGER, connection.closed()).await;
    Ok(())
}

/// Reads the requested digest and writes the blob this device holds for it, if any.
async fn respond(
    server: &BlobServer,
    connection: &Connection,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (mut send, mut recv) = connection.accept_bi().await?;
    let mut digest = [0u8; 32];
    recv.read_exact(&mut digest).await?;
    if let Some(blob) = server.lookup(&digest).await? {
        let affordable = server
            .budget
            .lock()
            .take(connection.remote_id(), blob.len());
        if affordable {
            send.write_all(blob.as_bytes()).await?;
        } else {
            log::debug!("[Sync] Team blob response budget spent for this window");
        }
    }
    send.finish()?;
    Ok(())
}

/// Fetches the blob whose SHA-256 hex digest is `blob_hash` from `provider` and checks
/// the received bytes against that digest.
pub async fn fetch(endpoint: &Endpoint, provider: EndpointId, blob_hash: &str) -> Result<String> {
    let digest: Digest = hex::decode(blob_hash)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| TeamError::Sync(format!("Invalid blob digest {blob_hash}")))?;
    let bytes = tokio::time::timeout(FETCH_TIMEOUT, request(endpoint, provider, &digest))
        .await
        .map_err(|_| TeamError::Sync(format!("Timed out fetching blob from {provider}")))??;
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

async fn request(endpoint: &Endpoint, provider: EndpointId, digest: &Digest) -> Result<Vec<u8>> {
    let connection = endpoint
        .connect(provider, TEAM_BLOB_ALPN)
        .await
        .map_err(|e| TeamError::Sync(format!("Failed to connect to {provider}: {e}")))?;
    let (mut send, mut recv) = connection
        .open_bi()
        .await
        .map_err(|e| TeamError::Sync(format!("Failed to open a stream to {provider}: {e}")))?;
    send.write_all(digest)
        .await
        .map_err(|e| TeamError::Sync(format!("Failed to request a blob from {provider}: {e}")))?;
    send.finish()
        .map_err(|e| TeamError::Sync(format!("Failed to request a blob from {provider}: {e}")))?;
    let bytes = recv
        .read_to_end(MAX_TEAM_BLOB_BYTES)
        .await
        .map_err(|e| TeamError::Sync(format!("Failed to read the blob from {provider}: {e}")))?;
    connection.close(0u32.into(), b"done");
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::servers::deployment::shared_tests;
    use iroh::protocol::Router;

    /// A device serving over `handler` and a device that can reach it.
    async fn serving(handler: impl ProtocolHandler) -> (Router, Endpoint, EndpointId) {
        let (server, _) = super::super::loopback_endpoint().await;
        let (client, client_lookup) = super::super::loopback_endpoint().await;
        client_lookup.add_endpoint_info(server.addr());
        let id = server.id();
        let router = Router::builder(server)
            .accept(TEAM_BLOB_ALPN, handler)
            .spawn();
        (router, client, id)
    }

    #[tokio::test]
    async fn a_published_blob_is_fetched_by_its_digest() {
        let published = PublishedBlobs::default();
        let blob_hash = published.insert("tombstone");
        let (router, client, server) =
            serving(BlobServer::new(published, shared_tests::pool().await)).await;
        assert_eq!(
            fetch(&client, server, &blob_hash).await.unwrap(),
            "tombstone"
        );
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_persisted_team_blob_is_served_without_being_published() {
        let (db, _, team, _) = shared_tests::setup().await;
        let blob = TeamRepository::new(db.clone())
            .get_blob(&team)
            .await
            .unwrap()
            .unwrap();
        let (router, client, server) =
            serving(BlobServer::new(PublishedBlobs::default(), db)).await;
        let fetched = fetch(&client, server, &crypto::sha256_hex(blob.as_bytes()))
            .await
            .unwrap();
        assert_eq!(fetched, blob);
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_blob_the_provider_does_not_hold_is_not_found() {
        let (router, client, server) = serving(BlobServer::new(
            PublishedBlobs::default(),
            shared_tests::pool().await,
        ))
        .await;
        let error = fetch(&client, server, &crypto::sha256_hex(b"never published"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("does not hold"), "{error}");
        router.shutdown().await.unwrap();
    }

    /// Answers every request with bytes matching no requested digest.
    #[derive(Debug)]
    struct ForgingServer;

    impl ProtocolHandler for ForgingServer {
        async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
            forge(&connection).await.map_err(AcceptError::from_boxed)
        }
    }

    async fn forge(
        connection: &Connection,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let (mut send, mut recv) = connection.accept_bi().await?;
        let mut digest = [0u8; 32];
        recv.read_exact(&mut digest).await?;
        send.write_all(b"forged").await?;
        send.finish()?;
        let _ = tokio::time::timeout(SERVE_LINGER, connection.closed()).await;
        Ok(())
    }

    #[tokio::test]
    async fn bytes_that_do_not_match_the_digest_are_refused() {
        let (router, client, server) = serving(ForgingServer).await;
        let error = fetch(&client, server, &crypto::sha256_hex(b"expected"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("does not match"), "{error}");
        router.shutdown().await.unwrap();
    }

    #[test]
    fn published_blobs_keep_the_most_recent() {
        let published = PublishedBlobs::default();
        published.insert("oldest");
        for index in 0..PUBLISHED_CAPACITY {
            published.insert(&format!("blob {index}"));
        }
        assert!(published.get(&crypto::sha256(b"oldest")).is_none());
        let newest = format!("blob {}", PUBLISHED_CAPACITY - 1);
        assert!(published.get(&crypto::sha256(newest.as_bytes())).is_some());
        // Publishing again moves a blob back to the most recent end.
        published.insert("blob 0");
        published.insert("one more");
        assert!(published.get(&crypto::sha256(b"blob 0")).is_some());
        assert!(published.get(&crypto::sha256(b"blob 1")).is_none());
    }

    #[tokio::test]
    async fn a_request_that_never_completes_is_dropped_at_the_deadline() {
        let server = BlobServer::new(PublishedBlobs::default(), shared_tests::pool().await)
            .with_deadline(Duration::from_millis(200));
        let (router, client, server_id) = serving(server).await;
        let connection = client.connect(server_id, TEAM_BLOB_ALPN).await.unwrap();
        let (mut send, _recv) = connection.open_bi().await.unwrap();
        // Fewer than the 32 digest bytes, on a stream the client never finishes.
        send.write_all(&[0u8; 8]).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), connection.closed())
            .await
            .expect("the server must give up on a request that never completes");
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn one_peer_cannot_spend_the_response_budget_of_the_others() {
        let published = PublishedBlobs::default();
        let blob_hash = published.insert("tombstone");
        let len = "tombstone".len();
        let server = BlobServer::new(published, shared_tests::pool().await)
            .with_response_budget(3 * len, len);
        let (router, client, server_id) = serving(server).await;
        let (other, other_lookup) = super::super::loopback_endpoint().await;
        other_lookup.add_endpoint_info(router.endpoint().addr());
        // A peer gets its share of the window, then nothing more...
        assert_eq!(
            fetch(&client, server_id, &blob_hash).await.unwrap(),
            "tombstone"
        );
        let refused = fetch(&client, server_id, &blob_hash).await.unwrap_err();
        assert!(refused.to_string().contains("does not hold"), "{refused}");
        // ...while another peer is still served.
        assert_eq!(
            fetch(&other, server_id, &blob_hash).await.unwrap(),
            "tombstone"
        );
        router.shutdown().await.unwrap();
    }
}
