//! Point-to-point transfer of the team blobs announced over gossip (ADR 0024).
//!
//! One gossip frame cannot carry a grown team blob, so the team topic only announces a
//! blob's version, size and SHA-256 digest, signed by the announcing member
//! ([`SyncMessage`]), and each peer fetches the blob from a device holding it over
//! [`TEAM_BLOB_ALPN`]. Fetched bytes must match the
//! digest, then the listener authenticates the blob like any other.
//!
//! A request carries the digest, the requester's control-plane signing identity and its
//! signature over `request_message`, which binds the digest to the requesting endpoint
//! that the QUIC handshake authenticates. The response is the blob or nothing. A device
//! serves a team blob only to a current member of that team and a removal tombstone
//! only to the member it removes, and charges the response to the signing identity,
//! which nobody can mint the way anyone mints endpoint keys.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use ed25519_dalek::{SigningKey, VerifyingKey};
use iroh::endpoint::{Connection, VarInt};
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::{Endpoint, EndpointId};
use iroh_gossip::api::GossipSender;
use sqlx::SqlitePool;

use super::protocol::{
    MAX_TEAM_BLOB_BYTES, SyncMessage, TEAM_BLOB_GROWTH_BUDGET_BYTES, ensure_fits_one_frame,
    peers_fetch,
};
use crate::domain::teams::error::{Result, TeamError};
use crate::domain::teams::repository::TeamRepository;
use crate::domain::teams::{control, crypto, envelope};

pub const TEAM_BLOB_ALPN: &[u8] = b"fadogen/team-blob/1";

/// Bound on one fetch, connection included, and on the serving side's answer to it.
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a served connection waits for the peer to close it after the response.
const SERVE_LINGER: Duration = Duration::from_secs(10);

/// Close code of a request the serving device gave up on.
const REQUEST_TIMED_OUT: VarInt = VarInt::from_u32(1);

/// Close code of a fetch that read the whole response.
const RESPONSE_READ: VarInt = VarInt::from_u32(2);

/// Most recent published team blobs kept for serving. A persisted team blob is served
/// even once evicted from here.
pub(super) const PUBLISHED_CAPACITY: usize = 16;

/// Byte bound on the published team blobs kept, the most recent one always included.
const PUBLISHED_MAX_BYTES: usize = 4 * MAX_TEAM_BLOB_BYTES;

/// Removal tombstones kept at once. A tombstone is never persisted, so it lives apart
/// from the recent team blobs, and only a newer tombstone can push it out.
const TOMBSTONE_CAPACITY: usize = 64;

/// How long a tombstone stays served and announced: the grace window a soft-evicted
/// device keeps its team for. A read does not end it, since every device of the
/// removed member signs with the same identity and an eviction applied on one of them
/// does not reach the others.
pub(super) const TOMBSTONE_RETENTION: Duration =
    Duration::from_secs(super::listener::EVICTION_GRACE_DAYS.unsigned_abs() * 24 * 60 * 60);

/// Blob bytes this device answers with per [`RESPONSE_WINDOW`], across every signing
/// identity. A member holding a digest could otherwise make it stream the whole blob
/// again and again; four full-size blobs a minute still serves every realistic team.
const RESPONSE_BUDGET_BYTES: usize = 4 * MAX_TEAM_BLOB_BYTES;

/// Blob bytes one signing identity gets per [`RESPONSE_WINDOW`], a quarter of the whole
/// budget, so that a single member cannot spend what the others need.
const SIGNER_RESPONSE_BUDGET_BYTES: usize = RESPONSE_BUDGET_BYTES / 4;

/// Window over which the response budgets are spent.
const RESPONSE_WINDOW: Duration = Duration::from_secs(60);

type Digest = [u8; 32];

/// A control-plane signing identity, the Ed25519 public key a member signs with.
type Signer = [u8; 32];

/// Length of a request: the digest, the signing identity, then its signature.
pub(super) const REQUEST_BYTES: usize = 32 + 32 + 64;

/// Response bytes answered within the current window, in total and per signing identity.
struct ResponseBudget {
    total: usize,
    per_signer: usize,
    started: Instant,
    spent: usize,
    spent_by_signer: HashMap<Signer, usize>,
}

impl ResponseBudget {
    fn new(total: usize, per_signer: usize) -> Self {
        Self {
            total,
            per_signer,
            started: Instant::now(),
            spent: 0,
            spent_by_signer: HashMap::new(),
        }
    }

    /// Spends `len` bytes of the current window for `signer`, or refuses when they
    /// exceed the signer's share or what remains of the whole budget.
    fn take(&mut self, signer: Signer, len: usize) -> bool {
        if self.started.elapsed() >= RESPONSE_WINDOW {
            self.started = Instant::now();
            self.spent = 0;
            self.spent_by_signer.clear();
        }
        let spent_by_signer = self.spent_by_signer.entry(signer).or_default();
        if self.spent + len > self.total || *spent_by_signer + len > self.per_signer {
            return false;
        }
        *spent_by_signer += len;
        self.spent += len;
        true
    }
}

/// A team blob announced on its topic.
struct Announced {
    digest: Digest,
    team_id: String,
    blob: Arc<str>,
}

/// A removal tombstone waiting for the member it removes.
struct Tombstone {
    team_id: String,
    blob: Arc<str>,
    version: u64,
    recipient: Signer,
    expires: Instant,
}

/// The blobs [`PublishedBlobs`] shares between the serving side and the publishers.
#[derive(Default)]
struct Held {
    /// Recently announced team blobs, oldest first.
    recent: VecDeque<Announced>,
    /// Removal tombstones within their retention, by digest.
    tombstones: HashMap<Digest, Tombstone>,
}

impl Held {
    /// Drops the tombstones whose retention ended by `now`.
    fn prune_tombstones(&mut self, now: Instant) {
        self.tombstones
            .retain(|_, tombstone| tombstone.expires > now);
    }
}

/// A blob this device serves, and who may fetch it.
enum Servable {
    /// A team blob, served to the current members of its team.
    Team { team_id: String, blob: Arc<str> },
    /// A removal tombstone, served only to the member it removes.
    Tombstone { recipient: Signer, blob: Arc<str> },
}

/// Blobs this device announced and still serves by digest: the recent team blobs and
/// the removal tombstones within their retention.
#[derive(Clone, Default)]
pub struct PublishedBlobs(Arc<parking_lot::Mutex<Held>>);

/// A tombstone within its retention, as it is announced again.
struct PendingTombstone {
    blob_hash: String,
    version: u64,
    size: usize,
    recipient: Signer,
}

impl PublishedBlobs {
    /// Keeps a team blob servable as the most recent entry and returns its SHA-256 hex
    /// digest.
    pub fn insert(&self, team_id: &str, blob: &str) -> String {
        let digest = crypto::sha256(blob.as_bytes());
        let mut held = self.0.lock();
        let recent = &mut held.recent;
        recent.retain(|announced| announced.digest != digest);
        recent.push_back(Announced {
            digest,
            team_id: team_id.to_string(),
            blob: Arc::from(blob),
        });
        while recent.len() > PUBLISHED_CAPACITY
            || (recent.len() > 1
                && recent
                    .iter()
                    .map(|announced| announced.blob.len())
                    .sum::<usize>()
                    > PUBLISHED_MAX_BYTES)
        {
            recent.pop_front();
        }
        hex::encode(digest)
    }

    /// Keeps a removal tombstone servable to every device of `recipient` until
    /// `TOMBSTONE_RETENTION` ends, and returns its SHA-256 hex digest.
    fn insert_tombstone(
        &self,
        team_id: &str,
        blob: &str,
        version: u64,
        recipient: Signer,
    ) -> String {
        let digest = crypto::sha256(blob.as_bytes());
        let now = Instant::now();
        let mut held = self.0.lock();
        held.prune_tombstones(now);
        held.tombstones.insert(
            digest,
            Tombstone {
                team_id: team_id.to_string(),
                blob: Arc::from(blob),
                version,
                recipient,
                expires: now + TOMBSTONE_RETENTION,
            },
        );
        while held.tombstones.len() > TOMBSTONE_CAPACITY {
            let Some(oldest) = held
                .tombstones
                .iter()
                .min_by_key(|(_, tombstone)| tombstone.expires)
                .map(|(digest, _)| *digest)
            else {
                break;
            };
            held.tombstones.remove(&oldest);
        }
        hex::encode(digest)
    }

    /// The tombstones of `team_id` within their retention.
    fn pending_tombstones(&self, team_id: &str) -> Vec<PendingTombstone> {
        let mut held = self.0.lock();
        held.prune_tombstones(Instant::now());
        held.tombstones
            .iter()
            .filter(|(_, tombstone)| tombstone.team_id == team_id)
            .map(|(digest, tombstone)| PendingTombstone {
                blob_hash: hex::encode(digest),
                version: tombstone.version,
                size: tombstone.blob.len(),
                recipient: tombstone.recipient,
            })
            .collect()
    }

    /// What this device holds for `digest` among the blobs it announced.
    fn find(&self, digest: &Digest) -> Option<Servable> {
        let mut held = self.0.lock();
        held.prune_tombstones(Instant::now());
        if let Some(tombstone) = held.tombstones.get(digest) {
            return Some(Servable::Tombstone {
                recipient: tombstone.recipient,
                blob: Arc::clone(&tombstone.blob),
            });
        }
        held.recent
            .iter()
            .find(|announced| announced.digest == *digest)
            .map(|announced| Servable::Team {
                team_id: announced.team_id.clone(),
                blob: Arc::clone(&announced.blob),
            })
    }
}

/// How this device announces blobs on the topic of one team: the team, the topic's sender,
/// the blobs the device serves, its endpoint and the signing key of its member, which signs
/// every announcement.
pub struct Announcer<'a> {
    pub team_id: &'a str,
    pub sender: &'a GossipSender,
    pub published: &'a PublishedBlobs,
    pub provider: EndpointId,
    pub signer: &'a SigningKey,
}

impl Announcer<'_> {
    /// Announces a team blob on its topic once this device serves it. A gossip send only
    /// queues the message, so this is safe under the team blob lock; peers fetch the blob
    /// outside theirs. A blob larger than peers fetch is refused before anything is served
    /// or announced: no peer could apply it, and the caller must report that instead.
    pub async fn publish(&self, blob: &str, version: u64) -> Result<()> {
        ensure_peers_fetch(blob, version)?;
        if blob.len() > TEAM_BLOB_GROWTH_BUDGET_BYTES {
            log::warn!(
                "[Sync] Team blob v{version} is {} bytes, past the {TEAM_BLOB_GROWTH_BUDGET_BYTES} bytes growth budget",
                blob.len()
            );
        }
        let blob_hash = self.published.insert(self.team_id, blob);
        self.announce(version, blob_hash, blob.len(), None).await
    }

    /// Publishes the tombstone of a member removal, served only to the removed member whose
    /// base64 signing identity is `recipient`. It never enters the recent team blobs: it
    /// stays servable to every device of that member until `TOMBSTONE_RETENTION` ends, and
    /// [`Self::announce_tombstones`] repeats its announcement meanwhile.
    pub async fn publish_tombstone(&self, blob: &str, version: u64, recipient: &str) -> Result<()> {
        ensure_peers_fetch(blob, version)?;
        let recipient = crypto::verifying_key_from_base64(recipient)?;
        let blob_hash =
            self.published
                .insert_tombstone(self.team_id, blob, version, recipient.to_bytes());
        let recipient = crypto::verifying_key_to_base64(&recipient);
        self.announce(version, blob_hash, blob.len(), Some(recipient))
            .await
    }

    /// Announces again the tombstones of the team within their retention, for a device of a
    /// removed member that missed their announcement or could not fetch the tombstone then.
    pub async fn announce_tombstones(&self) -> Result<()> {
        for tombstone in self.published.pending_tombstones(self.team_id) {
            let Ok(recipient) = VerifyingKey::from_bytes(&tombstone.recipient) else {
                continue;
            };
            let recipient = crypto::verifying_key_to_base64(&recipient);
            self.announce(
                tombstone.version,
                tombstone.blob_hash,
                tombstone.size,
                Some(recipient),
            )
            .await?;
        }
        Ok(())
    }

    /// Broadcasts the signed announcement of the blob whose SHA-256 hex digest is
    /// `blob_hash` and length `size`, for every member or, for a removal tombstone, for the
    /// member whose base64 signing identity is `recipient`.
    async fn announce(
        &self,
        version: u64,
        blob_hash: String,
        size: usize,
        recipient: Option<String>,
    ) -> Result<()> {
        let announcement = SyncMessage::announce(
            self.team_id,
            version,
            blob_hash,
            size,
            self.provider,
            recipient,
            self.signer,
        );
        let wire = serde_json::to_vec(&announcement)
            .map_err(|e| TeamError::Sync(format!("Failed to serialize: {e}")))?;
        // iroh-gossip queues a message too large for one frame, then silently stops sending
        // to every neighbor, as iroh-gossip#131 reports. Such a message fails here instead.
        ensure_fits_one_frame(&wire)?;
        self.sender
            .broadcast(Bytes::from(wire))
            .await
            .map_err(|e| TeamError::Sync(format!("Broadcast failed: {e}")))
    }
}

/// Refuses a blob no peer would fetch.
fn ensure_peers_fetch(blob: &str, version: u64) -> Result<()> {
    if peers_fetch(blob.len()) {
        return Ok(());
    }
    Err(TeamError::Sync(format!(
        "Team blob v{version} is {} bytes, above the {MAX_TEAM_BLOB_BYTES} bytes peers fetch",
        blob.len()
    )))
}

/// The message a requester signs: the ALPN, the digest and the requesting endpoint. The
/// QUIC handshake authenticates that endpoint, so a signature relayed from any other
/// connection no longer matches.
fn request_message(digest: &Digest, requester: &EndpointId) -> Vec<u8> {
    [
        TEAM_BLOB_ALPN,
        digest.as_slice(),
        requester.as_bytes().as_slice(),
    ]
    .concat()
}

/// The request `signer` sends from the `requester` endpoint for `digest`.
fn signed_request(
    digest: &Digest,
    signer: &SigningKey,
    requester: &EndpointId,
) -> [u8; REQUEST_BYTES] {
    let mut request = [0u8; REQUEST_BYTES];
    request[..32].copy_from_slice(digest);
    request[32..64].copy_from_slice(signer.verifying_key().as_bytes());
    request[64..].copy_from_slice(&crypto::sign(&request_message(digest, requester), signer));
    request
}

/// The digest a request names and its signing identity, when that identity signed it
/// for the connection's authenticated `requester`.
fn verify_request(
    request: &[u8; REQUEST_BYTES],
    requester: &EndpointId,
) -> Option<(Digest, Signer)> {
    let digest: Digest = request[..32].try_into().ok()?;
    let signer: Signer = request[32..64].try_into().ok()?;
    let signature: [u8; 64] = request[64..].try_into().ok()?;
    let key = VerifyingKey::from_bytes(&signer).ok()?;
    crypto::verify_signature(&request_message(&digest, requester), &signature, &key)
        .then_some((digest, signer))
}

/// Current members' signing identities per team, with the digest of the stored blob they
/// were read from.
type TeamMembers = HashMap<String, (String, HashSet<Signer>)>;

/// Serves team blobs by digest over [`TEAM_BLOB_ALPN`] to the signing identities allowed
/// to read them. A recently published team blob, or the persisted blob of a team found
/// through the digest index, goes to a current member of that team, and a removal
/// tombstone to the member it removes. The blob stays encrypted end to end.
pub struct BlobServer {
    published: PublishedBlobs,
    pool: SqlitePool,
    /// Bound on answering one request, from stream acceptance to the last response byte.
    deadline: Duration,
    /// Blob bytes answered within the current window, in total and per signing identity.
    budget: parking_lot::Mutex<ResponseBudget>,
    /// Members read from this device's own copy of each team, refreshed when it changes.
    members: parking_lot::Mutex<TeamMembers>,
    /// The age key teams are decrypted with, in place of the keychain identity.
    #[cfg(test)]
    secret_key: Option<String>,
}

impl BlobServer {
    pub fn new(published: PublishedBlobs, pool: SqlitePool) -> Self {
        Self {
            published,
            pool,
            deadline: FETCH_TIMEOUT,
            budget: parking_lot::Mutex::new(ResponseBudget::new(
                RESPONSE_BUDGET_BYTES,
                SIGNER_RESPONSE_BUDGET_BYTES,
            )),
            members: parking_lot::Mutex::new(TeamMembers::new()),
            #[cfg(test)]
            secret_key: None,
        }
    }

    /// Replaces the response budgets, so that a test sees responses stop once spent.
    #[cfg(test)]
    fn with_response_budget(mut self, total: usize, per_signer: usize) -> Self {
        self.budget = parking_lot::Mutex::new(ResponseBudget::new(total, per_signer));
        self
    }

    /// Replaces the request deadline, so that a test sees a stalled request dropped.
    #[cfg(test)]
    fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// Decrypts teams with `secret_key` instead of the keychain identity.
    #[cfg(test)]
    pub(super) fn with_secret_key(mut self, secret_key: &str) -> Self {
        self.secret_key = Some(secret_key.to_string());
        self
    }

    /// The age key this device decrypts its teams with.
    fn secret_key(&self) -> Result<Option<String>> {
        #[cfg(test)]
        if let Some(secret_key) = &self.secret_key {
            return Ok(Some(secret_key.clone()));
        }
        crate::domain::identity::service::get_private_key()
            .map_err(|e| TeamError::Identity(e.to_string()))
    }

    /// The blob `signer` may fetch for `digest` within its response budget.
    async fn grant(&self, digest: &Digest, signer: Signer) -> Result<Option<Arc<str>>> {
        let Some(blob) = self.authorize(digest, &signer).await? else {
            return Ok(None);
        };
        if !self.budget.lock().take(signer, blob.len()) {
            log::debug!("[Sync] Team blob response budget spent for this window");
            return Ok(None);
        }
        Ok(Some(blob))
    }

    /// The blob held for `digest` if `signer` may read it.
    async fn authorize(&self, digest: &Digest, signer: &Signer) -> Result<Option<Arc<str>>> {
        let (team_id, blob) = match self.published.find(digest) {
            Some(Servable::Tombstone { recipient, blob }) => {
                return Ok((recipient == *signer).then_some(blob));
            }
            Some(Servable::Team { team_id, blob }) => (team_id, blob),
            None => match TeamRepository::new(self.pool.clone())
                .find_blob_by_hash(&hex::encode(digest))
                .await?
            {
                Some((team_id, blob)) => (team_id, Arc::from(blob)),
                None => return Ok(None),
            },
        };
        Ok(self.is_member(&team_id, signer).await?.then_some(blob))
    }

    /// Whether `signer` is a current member of `team_id`, as this device's own copy of the
    /// team resolves its control plane, read again only once the stored blob changes.
    async fn is_member(&self, team_id: &str, signer: &Signer) -> Result<bool> {
        let repo = TeamRepository::new(self.pool.clone());
        let Some(stored_hash) = repo.get_blob_hash(team_id).await? else {
            return Ok(false);
        };
        if let Some((read_from, members)) = self.members.lock().get(team_id)
            && *read_from == stored_hash
        {
            return Ok(members.contains(signer));
        }
        let row = repo.get_by_id(team_id).await?;
        let (Some(blob), Some(genesis), Some(secret_key)) = (
            row.encrypted_blob,
            row.trusted_genesis_hash,
            self.secret_key()?,
        ) else {
            return Ok(false);
        };
        let members = member_identities(&blob, &secret_key, &genesis);
        let allowed = members.contains(signer);
        self.members.lock().insert(
            team_id.to_string(),
            (crypto::sha256_hex(blob.as_bytes()), members),
        );
        Ok(allowed)
    }
}

/// Signing identities of the current members of the team blob `blob`, as its control plane
/// resolves them once decrypted with `secret_key` against the anchor `genesis`. A team this
/// device can no longer decrypt has none.
pub(super) fn member_identities(blob: &str, secret_key: &str, genesis: &str) -> HashSet<Signer> {
    envelope::decrypt_team_blob(blob, secret_key, genesis)
        .map(|team| {
            control::fold::resolve(&team.control_log)
                .state
                .members()
                .filter_map(|member| {
                    crypto::verifying_key_from_base64(&member.signing_identity).ok()
                })
                .map(|key| key.to_bytes())
                .collect()
        })
        .unwrap_or_default()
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
        connection.close(REQUEST_TIMED_OUT, b"request timed out");
        return Err("team blob request timed out".into());
    };
    answered?;
    // The peer closes the connection once it has read the whole response; returning
    // earlier would drop the connection with the response still in flight.
    let _ = tokio::time::timeout(SERVE_LINGER, connection.closed()).await;
    Ok(())
}

/// Reads a signed request and writes the blob its signer may fetch, if any.
async fn respond(
    server: &BlobServer,
    connection: &Connection,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (mut send, mut recv) = connection.accept_bi().await?;
    let mut request = [0u8; REQUEST_BYTES];
    recv.read_exact(&mut request).await?;
    // Verified before any lookup, so a forged or relayed request reads nothing.
    let granted = match verify_request(&request, &connection.remote_id()) {
        Some((digest, signer)) => server.grant(&digest, signer).await?,
        None => None,
    };
    if let Some(blob) = granted {
        send.write_all(blob.as_bytes()).await?;
    }
    send.finish()?;
    Ok(())
}

/// Fetches the blob whose SHA-256 hex digest is `blob_hash` from `provider`, signing the
/// request as `signer`, and checks the received bytes against that digest.
pub async fn fetch(
    endpoint: &Endpoint,
    signer: &SigningKey,
    provider: EndpointId,
    blob_hash: &str,
) -> Result<String> {
    let digest: Digest = hex::decode(blob_hash)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| TeamError::Sync(format!("Invalid blob digest {blob_hash}")))?;
    let bytes = tokio::time::timeout(FETCH_TIMEOUT, request(endpoint, signer, provider, &digest))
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

async fn request(
    endpoint: &Endpoint,
    signer: &SigningKey,
    provider: EndpointId,
    digest: &Digest,
) -> Result<Vec<u8>> {
    let connection = endpoint
        .connect(provider, TEAM_BLOB_ALPN)
        .await
        .map_err(|e| TeamError::Sync(format!("Failed to connect to {provider}: {e}")))?;
    let (mut send, mut recv) = connection
        .open_bi()
        .await
        .map_err(|e| TeamError::Sync(format!("Failed to open a stream to {provider}: {e}")))?;
    send.write_all(&signed_request(digest, signer, &endpoint.id()))
        .await
        .map_err(|e| TeamError::Sync(format!("Failed to request a blob from {provider}: {e}")))?;
    send.finish()
        .map_err(|e| TeamError::Sync(format!("Failed to request a blob from {provider}: {e}")))?;
    let bytes = recv
        .read_to_end(MAX_TEAM_BLOB_BYTES)
        .await
        .map_err(|e| TeamError::Sync(format!("Failed to read the blob from {provider}: {e}")))?;
    connection.close(RESPONSE_READ, b"response read");
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::servers::deployment::shared_tests;
    use crate::domain::teams::model::TeamRole;
    use crate::domain::teams::service::TeamService;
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

    /// One more device that can reach the server behind `router`.
    async fn another_device(router: &Router) -> Endpoint {
        let (device, lookup) = super::super::loopback_endpoint().await;
        lookup.add_endpoint_info(router.endpoint().addr());
        device
    }

    /// The signing key of the member whose age key is `secret`.
    fn signer_of(secret: &str) -> SigningKey {
        TeamService::signing_keypair_from_secret(secret).unwrap()
    }

    /// A signing key no team knows.
    fn outsider(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    /// The blob a team stores, and its SHA-256 hex digest.
    async fn stored_blob(db: &SqlitePool, team: &str) -> (String, String) {
        let blob = TeamRepository::new(db.clone())
            .get_blob(team)
            .await
            .unwrap()
            .unwrap();
        let blob_hash = crypto::sha256_hex(blob.as_bytes());
        (blob, blob_hash)
    }

    #[tokio::test]
    async fn a_member_fetches_a_published_team_blob() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let published = PublishedBlobs::default();
        let blob_hash = published.insert(&team, "published");
        let server = BlobServer::new(published, db).with_secret_key(&secret);
        let (router, client, server_id) = serving(server).await;
        assert_eq!(
            fetch(&client, &signer_of(&secret), server_id, &blob_hash)
                .await
                .unwrap(),
            "published"
        );
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_persisted_team_blob_is_served_without_being_published() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let (blob, blob_hash) = stored_blob(&db, &team).await;
        let server = BlobServer::new(PublishedBlobs::default(), db).with_secret_key(&secret);
        let (router, client, server_id) = serving(server).await;
        assert_eq!(
            fetch(&client, &signer_of(&secret), server_id, &blob_hash)
                .await
                .unwrap(),
            blob
        );
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_blob_the_provider_does_not_hold_is_not_found() {
        let (db, secret, _, _) = shared_tests::setup().await;
        let server = BlobServer::new(PublishedBlobs::default(), db).with_secret_key(&secret);
        let (router, client, server_id) = serving(server).await;
        let error = fetch(
            &client,
            &signer_of(&secret),
            server_id,
            &crypto::sha256_hex(b"never published"),
        )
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
        let mut request = [0u8; REQUEST_BYTES];
        recv.read_exact(&mut request).await?;
        send.write_all(b"forged").await?;
        send.finish()?;
        let _ = tokio::time::timeout(SERVE_LINGER, connection.closed()).await;
        Ok(())
    }

    #[tokio::test]
    async fn bytes_that_do_not_match_the_digest_are_refused() {
        let (router, client, server) = serving(ForgingServer).await;
        let error = fetch(
            &client,
            &outsider(1),
            server,
            &crypto::sha256_hex(b"expected"),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("does not match"), "{error}");
        router.shutdown().await.unwrap();
    }

    #[test]
    fn published_blobs_keep_the_most_recent() {
        let published = PublishedBlobs::default();
        let held = |blob: &[u8]| published.find(&crypto::sha256(blob)).is_some();
        published.insert("team", "oldest");
        for index in 0..PUBLISHED_CAPACITY {
            published.insert("team", &format!("blob {index}"));
        }
        assert!(!held(b"oldest"));
        let newest = format!("blob {}", PUBLISHED_CAPACITY - 1);
        assert!(held(newest.as_bytes()));
        // Publishing again moves a blob back to the most recent end.
        published.insert("team", "blob 0");
        published.insert("team", "one more");
        assert!(held(b"blob 0"));
        assert!(!held(b"blob 1"));
    }

    #[tokio::test]
    async fn a_request_that_never_completes_is_dropped_at_the_deadline() {
        let server = BlobServer::new(PublishedBlobs::default(), shared_tests::pool().await)
            .with_deadline(Duration::from_millis(200));
        let (router, client, server_id) = serving(server).await;
        let connection = client.connect(server_id, TEAM_BLOB_ALPN).await.unwrap();
        let (mut send, _recv) = connection.open_bi().await.unwrap();
        // Fewer bytes than a request, on a stream the client never finishes.
        send.write_all(&[0u8; 8]).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), connection.closed())
            .await
            .expect("the server must give up on a request that never completes");
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn only_a_current_member_reads_a_team_blob() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let (blob, blob_hash) = stored_blob(&db, &team).await;
        let server = BlobServer::new(PublishedBlobs::default(), db).with_secret_key(&secret);
        let (router, client, server_id) = serving(server).await;
        // A valid signature from a key the team does not know reads nothing.
        let refused = fetch(&client, &outsider(7), server_id, &blob_hash)
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("does not hold"), "{refused}");
        assert_eq!(
            fetch(&client, &signer_of(&secret), server_id, &blob_hash)
                .await
                .unwrap(),
            blob
        );
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_member_request_relayed_from_another_endpoint_reads_nothing() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let (_, blob_hash) = stored_blob(&db, &team).await;
        let server = BlobServer::new(PublishedBlobs::default(), db).with_secret_key(&secret);
        let (router, member, server_id) = serving(server).await;
        let relay = another_device(&router).await;
        let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
        // The member signed for its own endpoint, and the relay replays those bytes.
        let request = signed_request(&digest, &signer_of(&secret), &member.id());
        let connection = relay.connect(server_id, TEAM_BLOB_ALPN).await.unwrap();
        let (mut send, mut recv) = connection.open_bi().await.unwrap();
        send.write_all(&request).await.unwrap();
        send.finish().unwrap();
        assert!(
            recv.read_to_end(MAX_TEAM_BLOB_BYTES)
                .await
                .unwrap()
                .is_empty()
        );
        connection.close(RESPONSE_READ, b"response read");
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn one_member_cannot_spend_the_response_budget_of_the_others() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let other_secret = crypto::test_helpers::generate_secret_key();
        TeamService::with_key(db.clone(), secret.clone())
            .add_member(
                &team,
                &crate::domain::identity::service::derive_public_key(&other_secret).unwrap(),
                &crypto::verifying_key_to_base64(&signer_of(&other_secret).verifying_key()),
                "Other",
                TeamRole::Member,
            )
            .await
            .unwrap();
        let (blob, blob_hash) = stored_blob(&db, &team).await;
        let server = BlobServer::new(PublishedBlobs::default(), db)
            .with_secret_key(&secret)
            .with_response_budget(3 * blob.len(), blob.len());
        let (router, member, server_id) = serving(server).await;
        let second_endpoint = another_device(&router).await;
        let other = another_device(&router).await;
        // A member gets its share of the window, then nothing more, from any endpoint...
        assert_eq!(
            fetch(&member, &signer_of(&secret), server_id, &blob_hash)
                .await
                .unwrap(),
            blob
        );
        for device in [&member, &second_endpoint] {
            let refused = fetch(device, &signer_of(&secret), server_id, &blob_hash)
                .await
                .unwrap_err();
            assert!(refused.to_string().contains("does not hold"), "{refused}");
        }
        // ...while another member is still served.
        assert_eq!(
            fetch(&other, &signer_of(&other_secret), server_id, &blob_hash)
                .await
                .unwrap(),
            blob
        );
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn throwaway_endpoints_cannot_spend_the_budget_a_member_needs() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let (blob, blob_hash) = stored_blob(&db, &team).await;
        // The window answers four copies of the blob, one per signing identity.
        let server = BlobServer::new(PublishedBlobs::default(), db)
            .with_secret_key(&secret)
            .with_response_budget(4 * blob.len(), blob.len());
        let (router, member, server_id) = serving(server).await;
        // Endpoint and signing keys cost nothing, yet four fresh ones spend nothing...
        for seed in 1..=4 {
            let throwaway = another_device(&router).await;
            let _ = fetch(&throwaway, &outsider(seed), server_id, &blob_hash).await;
        }
        // ...and the team member still gets the blob.
        assert_eq!(
            fetch(&member, &signer_of(&secret), server_id, &blob_hash)
                .await
                .unwrap(),
            blob
        );
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_tombstone_reaches_every_device_of_the_member_it_removes_and_no_one_else() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let removed = signer_of(&crypto::test_helpers::generate_secret_key());
        let published = PublishedBlobs::default();
        let blob_hash =
            published.insert_tombstone(&team, "tombstone", 3, removed.verifying_key().to_bytes());
        let server = BlobServer::new(published.clone(), db).with_secret_key(&secret);
        let (router, first_device, server_id) = serving(server).await;
        let second_device = another_device(&router).await;
        // A current member is not the member the tombstone removes...
        let refused = fetch(&first_device, &signer_of(&secret), server_id, &blob_hash)
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("does not hold"), "{refused}");
        // ...while every device of the removed member signs with its identity and gets the
        // tombstone, however many of them already read it.
        assert_eq!(
            fetch(&first_device, &removed, server_id, &blob_hash)
                .await
                .unwrap(),
            "tombstone"
        );
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(
                fetch(&second_device, &removed, server_id, &blob_hash)
                    .await
                    .unwrap(),
                "tombstone"
            );
        }
        assert_eq!(published.pending_tombstones(&team).len(), 1);
        router.shutdown().await.unwrap();
    }

    #[test]
    fn tombstones_outlive_the_recent_team_blobs_until_they_expire() {
        let published = PublishedBlobs::default();
        published.insert_tombstone("team", "tombstone", 2, [1u8; 32]);
        for index in 0..=PUBLISHED_CAPACITY {
            published.insert("team", &format!("blob {index}"));
        }
        assert_eq!(published.pending_tombstones("team").len(), 1);
        assert!(matches!(
            published.find(&crypto::sha256(b"tombstone")),
            Some(Servable::Tombstone { .. })
        ));
        published
            .0
            .lock()
            .prune_tombstones(Instant::now() + TOMBSTONE_RETENTION + Duration::from_secs(1));
        assert!(published.pending_tombstones("team").is_empty());
        assert!(published.find(&crypto::sha256(b"tombstone")).is_none());
    }
}
