//! Point-to-point transfer of the team blobs announced over gossip (ADR 0024).
//!
//! One gossip frame cannot carry a grown team blob, so the team topic only announces a
//! blob's version, size and SHA-256 digest, signed by the announcing member
//! ([`SyncMessage`]), and each peer fetches the blob from a device holding it over
//! [`TEAM_BLOB_ALPN`]. Fetched bytes must match the
//! digest, then the listener authenticates the blob like any other.
//!
//! A request carries the digest, the announced size, the requester's control-plane signing
//! identity and its signature over `request_message`, which binds the digest and the size
//! to the requesting endpoint that the QUIC handshake authenticates. The response is the
//! blob or nothing, and only a blob of exactly that size is sent. A device serves a team
//! blob only to a current member of that team and a removal tombstone only to the member
//! it removes, and charges the response to the signing identity, which nobody can mint
//! the way anyone mints endpoint keys.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use ed25519_dalek::{SigningKey, VerifyingKey};
use iroh::endpoint::{Connection, ConnectionError, ReadError, SendStream, VarInt};
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::{Endpoint, EndpointId};
use iroh_gossip::api::GossipSender;
use sqlx::SqlitePool;

use super::announcement_sequence::AnnouncementSequence;
use super::protocol::{
    AnnouncedBlob, MAX_TEAM_BLOB_BYTES, SyncMessage, TEAM_BLOB_GROWTH_BUDGET_BYTES,
    ensure_fits_one_frame, peers_fetch,
};
use crate::domain::teams::error::{Result, TeamError};
use crate::domain::teams::repository::TeamRepository;
use crate::domain::teams::{control, crypto, envelope};

pub const TEAM_BLOB_ALPN: &[u8] = b"fadogen/team-blob/1";

/// Time a fetch gets to connect and get an answer going, and a serving device to receive
/// a request.
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// Least transfer rate a response is given time for, one second per MiB, so that the
/// largest team blob still crosses a slow relayed path.
const MIN_TRANSFER_BYTES_PER_SECOND: usize = 1024 * 1024;

/// How long a served connection waits for the peer to close it after the response.
const SERVE_LINGER: Duration = Duration::from_secs(10);

/// Close code of a request the serving device gave up on.
const REQUEST_TIMED_OUT: VarInt = VarInt::from_u32(1);

/// Close code of a fetch that read the whole response.
const RESPONSE_READ: VarInt = VarInt::from_u32(2);

/// Close code of a request this device answers with nothing: it holds no blob of that digest
/// and size its signer may fetch, or the request does not verify.
const NOT_HELD: VarInt = VarInt::from_u32(3);

/// How long a refused request waits for its peer to acknowledge the empty answer before the
/// connection is closed.
const REFUSAL_WAIT: Duration = Duration::from_secs(2);

/// Most recent published team blobs kept for serving. A persisted team blob is served
/// even once evicted from here.
pub(super) const PUBLISHED_CAPACITY: usize = 16;

/// Byte bound on the published team blobs kept, the most recent one always included.
const PUBLISHED_MAX_BYTES: usize = 8 * TEAM_BLOB_GROWTH_BUDGET_BYTES;

/// How long a tombstone stays served and announced: the grace window a soft-evicted
/// device keeps its team for. A read does not end it, since every device of the
/// removed member signs with the same identity and an eviction applied on one of them
/// does not reach the others.
pub(super) const TOMBSTONE_RETENTION: Duration =
    Duration::from_secs(super::listener::EVICTION_GRACE_DAYS.unsigned_abs() * 24 * 60 * 60);

/// The RFC 3339 instant the retention of a tombstone published at `now` ends, which the
/// removal that produced it records.
pub(crate) fn tombstone_expiry(now: chrono::DateTime<chrono::Utc>) -> String {
    (now + chrono::Duration::days(super::listener::EVICTION_GRACE_DAYS)).to_rfc3339()
}

/// Blob bytes this device answers with per [`RESPONSE_WINDOW`], across every signing
/// identity. A member holding a digest could otherwise make it stream the whole blob
/// again and again; eight growth budgets a minute still serves every realistic team.
const RESPONSE_BUDGET_BYTES: usize = 8 * TEAM_BLOB_GROWTH_BUDGET_BYTES;

/// Blob bytes one signing identity gets per [`RESPONSE_WINDOW`], a quarter of the whole
/// budget, so that a single member cannot spend what the others need.
const SIGNER_RESPONSE_BUDGET_BYTES: usize = RESPONSE_BUDGET_BYTES / 4;

/// Window over which the response budgets are spent.
const RESPONSE_WINDOW: Duration = Duration::from_secs(60);

type Digest = [u8; 32];

/// A control-plane signing identity, the Ed25519 public key a member signs with.
type Signer = [u8; 32];

/// Length of a request: the digest, the announced size, the signing identity, then its
/// signature.
pub(super) const REQUEST_BYTES: usize = 32 + 8 + 32 + 64;

/// Response bytes answered within the current window, in total and per signing identity.
struct ResponseBudget {
    total: usize,
    per_signer: usize,
    started: Instant,
    spent: usize,
    spent_by_signer: HashMap<Signer, usize>,
    /// Signers a persisted blob is being read for, so that a concurrent request of theirs
    /// reads none.
    reading: HashSet<Signer>,
}

impl ResponseBudget {
    fn new(total: usize, per_signer: usize) -> Self {
        Self {
            total,
            per_signer,
            started: Instant::now(),
            spent: 0,
            spent_by_signer: HashMap::new(),
            reading: HashSet::new(),
        }
    }

    /// Spends `len` bytes of the current window for `signer`, or refuses once the signer
    /// spent its share or the window spent the whole budget. A response starting under
    /// both is answered in full, however large, so that no team blob is too large to ever
    /// be served, and it counts entirely against the window.
    fn take(&mut self, signer: Signer, len: usize) -> bool {
        if !self.has_room(&signer) {
            return false;
        }
        *self.spent_by_signer.entry(signer).or_default() += len;
        self.spent += len;
        true
    }

    /// Whether the window still answers `signer`: neither its share nor the whole budget
    /// is spent.
    fn has_room(&mut self, signer: &Signer) -> bool {
        if self.started.elapsed() >= RESPONSE_WINDOW {
            self.started = Instant::now();
            self.spent = 0;
            self.spent_by_signer.clear();
        }
        self.spent < self.total
            && self
                .spent_by_signer
                .get(signer)
                .copied()
                .unwrap_or_default()
                < self.per_signer
    }

    /// Reserves the reading of a persisted blob of `len` bytes for `signer`, when no other
    /// request of theirs is reading one, and spends those bytes at once as [`Self::take`]
    /// does. A request arriving while the blob loads thus finds them spent, and a read that
    /// ends without an answer still costs its signer, so that cancelling reads cannot hold
    /// the window at no cost.
    fn reserve_read(&mut self, signer: &Signer, len: usize) -> bool {
        if self.reading.contains(signer) || !self.take(*signer, len) {
            return false;
        }
        self.reading.insert(*signer);
        true
    }
}

/// The reading of a persisted blob reserved for one signer, its bytes already spent, and
/// released when dropped. The request holds it until it returns, so that the concurrent
/// requests of one signer read the database once.
struct PersistedRead<'a> {
    budget: &'a parking_lot::Mutex<ResponseBudget>,
    signer: Signer,
}

impl<'a> PersistedRead<'a> {
    /// Reserves the reading of `len` bytes for `signer`, unless
    /// [`ResponseBudget::reserve_read`] refuses.
    fn reserve(
        budget: &'a parking_lot::Mutex<ResponseBudget>,
        signer: Signer,
        len: usize,
    ) -> Option<Self> {
        let reserved = budget.lock().reserve_read(&signer, len);
        reserved.then(|| Self { budget, signer })
    }
}

impl Drop for PersistedRead<'_> {
    fn drop(&mut self) {
        self.budget.lock().reading.remove(&self.signer);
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
    /// Its place in the order this device recorded its removals.
    order: u64,
}

/// The blobs [`PublishedBlobs`] shares between the serving side and the publishers.
#[derive(Default)]
struct Held {
    /// Recently announced team blobs, oldest first.
    recent: VecDeque<Announced>,
    /// Removal tombstones within their retention, by digest.
    tombstones: HashMap<Digest, Tombstone>,
    /// The place the next tombstone held takes in the order of removals.
    next_order: u64,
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
    /// `TOMBSTONE_RETENTION` ends, or until its first expiry when it is held already, and
    /// returns its SHA-256 hex digest.
    fn insert_tombstone(
        &self,
        team_id: &str,
        blob: &str,
        version: u64,
        recipient: Signer,
    ) -> String {
        let expires = Instant::now() + TOMBSTONE_RETENTION;
        self.hold_tombstone(team_id, blob, version, recipient, expires)
    }

    /// Keeps a removal tombstone servable to every device of `recipient` until `expires`,
    /// and returns its SHA-256 hex digest. No count bounds the tombstones held, since only a
    /// removal by this device adds one. A tombstone takes its place in the order of removals
    /// when it is first held.
    fn hold_tombstone(
        &self,
        team_id: &str,
        blob: &str,
        version: u64,
        recipient: Signer,
        expires: Instant,
    ) -> String {
        let digest = crypto::sha256(blob.as_bytes());
        let mut guard = self.0.lock();
        let held = &mut *guard;
        held.prune_tombstones(Instant::now());
        if let std::collections::hash_map::Entry::Vacant(entry) = held.tombstones.entry(digest) {
            entry.insert(Tombstone {
                team_id: team_id.to_string(),
                blob: Arc::from(blob),
                version,
                recipient,
                expires,
                order: held.next_order,
            });
            held.next_order += 1;
        }
        hex::encode(digest)
    }

    /// Serves again the tombstones that the removals of this device recorded, as long as
    /// their retention runs, as when sync starts after a restart, and returns the teams of
    /// those it did not hold yet, once each. The order of removals is restored under one
    /// lock, so that no announcement round sees it half restored: every recorded tombstone,
    /// held already or not, takes its place again in the order the removals recorded them,
    /// and a tombstone held but not among the records read, published after they were read,
    /// goes after them. A record that does not parse is skipped.
    pub async fn load_tombstones(&self, pool: &SqlitePool) -> Result<Vec<String>> {
        let now = chrono::Utc::now();
        let recorded: Vec<_> = TeamRepository::new(pool.clone())
            .pending_tombstones(&now.to_rfc3339())
            .await?
            .into_iter()
            .filter_map(|tombstone| {
                let remaining = chrono::DateTime::parse_from_rfc3339(&tombstone.expires_at)
                    .ok()
                    .and_then(|expires| {
                        (expires.with_timezone(&chrono::Utc) - now).to_std().ok()
                    })?;
                let recipient = crypto::verifying_key_from_base64(&tombstone.recipient).ok()?;
                let digest = crypto::sha256(tombstone.blob.as_bytes());
                Some((digest, tombstone, recipient.to_bytes(), remaining))
            })
            .collect();
        let recorded_digests: HashSet<Digest> =
            recorded.iter().map(|(digest, ..)| *digest).collect();
        let mut guard = self.0.lock();
        let held = &mut *guard;
        let loaded_at = Instant::now();
        held.prune_tombstones(loaded_at);
        let mut unrecorded: Vec<(u64, Digest)> = held
            .tombstones
            .iter()
            .filter(|(digest, _)| !recorded_digests.contains(*digest))
            .map(|(digest, tombstone)| (tombstone.order, *digest))
            .collect();
        unrecorded.sort_unstable();
        let mut added = Vec::new();
        for (digest, tombstone, recipient, remaining) in recorded {
            let order = held.next_order;
            held.next_order += 1;
            match held.tombstones.entry(digest) {
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    entry.get_mut().order = order;
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(Tombstone {
                        team_id: tombstone.team_id.clone(),
                        blob: Arc::from(tombstone.blob.as_str()),
                        version: tombstone.version as u64,
                        recipient,
                        expires: loaded_at + remaining,
                        order,
                    });
                    if !added.contains(&tombstone.team_id) {
                        added.push(tombstone.team_id);
                    }
                }
            }
        }
        for (_, digest) in unrecorded {
            if let Some(tombstone) = held.tombstones.get_mut(&digest) {
                tombstone.order = held.next_order;
                held.next_order += 1;
            }
        }
        Ok(added)
    }

    /// The tombstones of `team_id` within their retention, in the order of removals: the order
    /// they were first held, which each load of the recorded tombstones restores to the order
    /// their removals recorded them, so that announcing them again gives the latest removal of
    /// a member the highest sequence.
    fn pending_tombstones(&self, team_id: &str) -> Vec<PendingTombstone> {
        let mut held = self.0.lock();
        held.prune_tombstones(Instant::now());
        let mut pending: Vec<_> = held
            .tombstones
            .iter()
            .filter(|(_, tombstone)| tombstone.team_id == team_id)
            .collect();
        pending.sort_by_key(|(_, tombstone)| tombstone.order);
        pending
            .into_iter()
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
    /// Orders the announcements of this device.
    pub sequence: &'a AnnouncementSequence,
    /// The versions the recent blobs of each team sign, which each announced team blob records.
    pub versions: &'a super::state::BlobVersions,
}

impl Announcer<'_> {
    /// Announces a team blob on its topic once this device serves it, and returns whether it
    /// did. A gossip send only queues the message, so this is safe under the team blob lock;
    /// peers fetch the blob outside theirs. A blob larger than peers fetch is refused before
    /// anything is served or announced: no peer could apply it, and the caller must report
    /// that instead. A blob the team no longer stores once its sequence is drawn is not
    /// announced, since its announcement would follow the one of the blob that replaced it.
    /// An announced blob records the version it signs, which announcing it again carries.
    pub async fn publish(&self, blob: &str, version: u64) -> Result<bool> {
        ensure_peers_fetch(blob, version)?;
        if blob.len() > TEAM_BLOB_GROWTH_BUDGET_BYTES {
            log::warn!(
                "[Sync] Team blob v{version} is {} bytes, past the {TEAM_BLOB_GROWTH_BUDGET_BYTES} bytes growth budget",
                blob.len()
            );
        }
        let blob_hash = crypto::sha256_hex(blob.as_bytes());
        let Some(sequence) = self
            .sequence
            .next_for_stored(self.team_id, &blob_hash)
            .await?
        else {
            return Ok(false);
        };
        self.versions
            .write()
            .await
            .entry(self.team_id.to_string())
            .or_default()
            .record(blob_hash.clone(), version);
        self.published.insert(self.team_id, blob);
        self.announce(sequence, version, blob_hash, blob.len(), None)
            .await?;
        Ok(true)
    }

    /// Publishes the tombstone of a member removal, served only to the removed member whose
    /// base64 signing identity is `recipient`. It never enters the recent team blobs: it
    /// stays servable to every device of that member until `TOMBSTONE_RETENTION` ends, and
    /// [`Self::announce_tombstones`] repeats its announcement meanwhile. The removal that
    /// produced it recorded it, so that sync serves it again after a restart.
    pub async fn publish_tombstone(&self, blob: &str, version: u64, recipient: &str) -> Result<()> {
        ensure_peers_fetch(blob, version)?;
        let recipient = crypto::verifying_key_from_base64(recipient)?;
        // Held from the insertion to the announcement, so that a round announcing the older
        // tombstones again never gives one of them a later sequence.
        let _turn = self.sequence.tombstone_turn(self.team_id).await;
        let blob_hash =
            self.published
                .insert_tombstone(self.team_id, blob, version, recipient.to_bytes());
        let recipient = crypto::verifying_key_to_base64(&recipient);
        // A tombstone is never the stored team blob, so no stored blob replaces it.
        let sequence = self.sequence.next().await?;
        self.announce(sequence, version, blob_hash, blob.len(), Some(recipient))
            .await
    }

    /// Announces again the tombstones of the team within their retention, for a device of a
    /// removed member that missed their announcement or could not fetch the tombstone then.
    /// They go out in the order their removals recorded them, under the turn of the team that
    /// the publication of a new tombstone takes as well, so that the tombstone of the latest
    /// removal of a member takes the highest sequence and replaces the earlier ones in the
    /// lane that waits for them. A sequence that cannot be drawn ends the round with that
    /// failure, since the later tombstones would fail the same way, while a failed broadcast
    /// leaves them to announce and the round returns the first such failure at its end.
    pub async fn announce_tombstones(&self) -> Result<()> {
        if self.published.pending_tombstones(self.team_id).is_empty() {
            return Ok(());
        }
        let _turn = self.sequence.tombstone_turn(self.team_id).await;
        let mut failure = None;
        for tombstone in self.published.pending_tombstones(self.team_id) {
            let Ok(recipient) = VerifyingKey::from_bytes(&tombstone.recipient) else {
                continue;
            };
            let recipient = crypto::verifying_key_to_base64(&recipient);
            let sequence = self.sequence.next().await?;
            if let Err(e) = self
                .announce(
                    sequence,
                    tombstone.version,
                    tombstone.blob_hash,
                    tombstone.size,
                    Some(recipient),
                )
                .await
            {
                failure.get_or_insert(e);
            }
        }
        match failure {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Broadcasts the announcement of the blob whose SHA-256 hex digest is `blob_hash` and
    /// length `size`, signed under `sequence`, for every member or, for a removal tombstone,
    /// for the member whose base64 signing identity is `recipient`.
    async fn announce(
        &self,
        sequence: u64,
        version: u64,
        blob_hash: String,
        size: usize,
        recipient: Option<String>,
    ) -> Result<()> {
        let blob = AnnouncedBlob {
            version,
            blob_hash,
            size,
        };
        let announcement = SyncMessage::announce(
            self.team_id,
            sequence,
            blob,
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
fn signed_request(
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
fn verify_request(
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

/// Current members' signing identities per team, with the digest of the stored blob they
/// were read from.
type TeamMembers = HashMap<String, (String, HashSet<Signer>)>;

/// Serves team blobs by digest over [`TEAM_BLOB_ALPN`] to the signing identities allowed
/// to read them, under the exact length a request announces. A recently published team
/// blob, or the persisted blob of a team found through the digest index, goes to a current
/// member of that team, and a removal tombstone to the member it removes. The blob stays
/// encrypted end to end.
pub struct BlobServer {
    published: PublishedBlobs,
    pool: SqlitePool,
    /// Bound on answering one request, from stream acceptance to the last response byte.
    deadline: Duration,
    /// Blob bytes answered within the current window, in total and per signing identity.
    budget: parking_lot::Mutex<ResponseBudget>,
    /// Members read from this device's own copy of each team, refreshed when it changes.
    members: parking_lot::Mutex<TeamMembers>,
    /// Held by the one request that reads a changed copy for its members, so that concurrent
    /// requests read that copy once.
    member_reading: tokio::sync::Mutex<()>,
    /// The age key teams are decrypted with, in place of the keychain identity.
    #[cfg(test)]
    secret_key: Option<String>,
    /// Persisted team blobs read to answer requests, so that a test sees which ones did.
    #[cfg(test)]
    blob_loads: std::sync::atomic::AtomicUsize,
    /// Stored copies read to learn their members, so that a test sees how many requests did.
    #[cfg(test)]
    member_reads: std::sync::atomic::AtomicUsize,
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
            member_reading: tokio::sync::Mutex::new(()),
            #[cfg(test)]
            secret_key: None,
            #[cfg(test)]
            blob_loads: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            member_reads: std::sync::atomic::AtomicUsize::new(0),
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

    /// Blob bytes answered within the current window, so that a test sees what requests
    /// cost this device.
    #[cfg(test)]
    pub(super) fn answered_bytes(&self) -> usize {
        self.budget.lock().spent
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

    /// The blob `signer` may fetch for `digest` within its response budget, only when its
    /// length is the announced `size`. Membership, length and budget are checked before a
    /// persisted blob is read, so a refused request reads none, and a wrong size is charged
    /// nothing.
    async fn grant(
        &self,
        digest: &Digest,
        size: usize,
        signer: Signer,
    ) -> Result<Option<Arc<str>>> {
        // A persisted blob comes with its reserved reading, whose bytes are already spent.
        let (blob, read) = match self.published.find(digest) {
            Some(Servable::Tombstone { recipient, blob }) => {
                ((recipient == signer).then_some(blob), None)
            }
            Some(Servable::Team { team_id, blob }) => (
                self.is_member(&team_id, &signer).await?.then_some(blob),
                None,
            ),
            None => match self.read_persisted(digest, size, &signer).await? {
                Some((blob, read)) => (Some(blob), Some(read)),
                None => (None, None),
            },
        };
        // Served only under its exact length, so that an announcement understating the size
        // of a genuine blob makes its holder send nothing.
        let Some(blob) = blob.filter(|blob| blob.len() == size) else {
            return Ok(None);
        };
        if read.is_none() && !self.budget.lock().take(signer, blob.len()) {
            log::debug!("[Sync] Team blob response budget spent for this window");
            return Ok(None);
        }
        Ok(Some(blob))
    }

    /// The persisted team blob whose digest is `digest`, with the reading of its `size` bytes
    /// reserved for `signer`. It is read only once `signer` is known to be a current member
    /// of its team, its stored length is the announced `size`, and the window, which spends
    /// those bytes before the blob loads, still answers `signer` with no other request of
    /// theirs reading one. Members racing for a blob that fills the window thus load it once.
    async fn read_persisted(
        &self,
        digest: &Digest,
        size: usize,
        signer: &Signer,
    ) -> Result<Option<(Arc<str>, PersistedRead<'_>)>> {
        let repo = TeamRepository::new(self.pool.clone());
        let blob_hash = hex::encode(digest);
        let Some((team_id, len)) = repo.find_team_by_blob_hash(&blob_hash).await? else {
            return Ok(None);
        };
        if !self.is_member(&team_id, signer).await? || len != size as u64 {
            return Ok(None);
        }
        let Some(read) = PersistedRead::reserve(&self.budget, *signer, size) else {
            return Ok(None);
        };
        #[cfg(test)]
        {
            self.blob_loads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        // The stored blob may have changed since its team was found.
        Ok(repo
            .find_blob_by_hash(&blob_hash)
            .await?
            .filter(|(found, _)| *found == team_id)
            .map(|(_, blob)| (Arc::from(blob), read)))
    }

    /// Whether `signer` is a current member of `team_id`, as this device's own copy of the
    /// team resolves its control plane, read again only once the stored blob changes. One
    /// request at a time reads a changed copy, and the requests that waited for it take the
    /// members it read.
    async fn is_member(&self, team_id: &str, signer: &Signer) -> Result<bool> {
        let repo = TeamRepository::new(self.pool.clone());
        if let Some(allowed) = self.cached_member(&repo, team_id, signer).await? {
            return Ok(allowed);
        }
        let _reading = self.member_reading.lock().await;
        if let Some(allowed) = self.cached_member(&repo, team_id, signer).await? {
            return Ok(allowed);
        }
        // The copy is read only once this device holds what decrypts it.
        let (Some(secret_key), Some(genesis)) = (
            self.secret_key()?,
            repo.get_trusted_genesis_hash(team_id).await?,
        ) else {
            return Ok(false);
        };
        #[cfg(test)]
        {
            self.member_reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let Some(blob) = repo.get_blob(team_id).await? else {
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

    /// Whether the members cached for `team_id` admit `signer`, when they were read from the
    /// blob the team stores now, or `None` when that blob must be read again. A team without
    /// a stored blob admits no one.
    async fn cached_member(
        &self,
        repo: &TeamRepository,
        team_id: &str,
        signer: &Signer,
    ) -> Result<Option<bool>> {
        let Some(stored_hash) = repo.get_blob_hash(team_id).await? else {
            return Ok(Some(false));
        };
        Ok(self
            .members
            .lock()
            .get(team_id)
            .filter(|(read_from, _)| *read_from == stored_hash)
            .map(|(_, members)| members.contains(signer)))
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

/// Outcome of serving one request, whose error is only logged.
type Served<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Time a transfer of `len` bytes takes at [`MIN_TRANSFER_BYTES_PER_SECOND`].
fn transfer_time(len: usize) -> Duration {
    Duration::from_secs(len.div_ceil(MIN_TRANSFER_BYTES_PER_SECOND) as u64)
}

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
async fn fetch_within(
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
            fetch(
                &client,
                &signer_of(&secret),
                server_id,
                &blob_hash,
                "published".len()
            )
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
            fetch(
                &client,
                &signer_of(&secret),
                server_id,
                &blob_hash,
                blob.len()
            )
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
            MAX_TEAM_BLOB_BYTES,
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
            MAX_TEAM_BLOB_BYTES,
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
        let refused = fetch(&client, &outsider(7), server_id, &blob_hash, blob.len())
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("does not hold"), "{refused}");
        assert_eq!(
            fetch(
                &client,
                &signer_of(&secret),
                server_id,
                &blob_hash,
                blob.len()
            )
            .await
            .unwrap(),
            blob
        );
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_member_request_relayed_from_another_endpoint_reads_nothing() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let (blob, blob_hash) = stored_blob(&db, &team).await;
        let server = BlobServer::new(PublishedBlobs::default(), db).with_secret_key(&secret);
        let (router, member, server_id) = serving(server).await;
        let relay = another_device(&router).await;
        let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
        // The member signed for its own endpoint, and the relay replays those bytes.
        let request = signed_request(&digest, blob.len(), &signer_of(&secret), &member.id());
        let connection = relay.connect(server_id, TEAM_BLOB_ALPN).await.unwrap();
        let (mut send, mut recv) = connection.open_bi().await.unwrap();
        send.write_all(&request).await.unwrap();
        send.finish().unwrap();
        // The serving device refuses it with an empty answer, or with its close code when
        // that arrives first, sending no byte either way.
        match recv.read_to_end(MAX_TEAM_BLOB_BYTES).await {
            Ok(answer) => assert!(answer.is_empty()),
            Err(refused) => assert!(
                matches!(
                    &refused,
                    iroh::endpoint::ReadToEndError::Read(ReadError::ConnectionLost(
                        ConnectionError::ApplicationClosed(close)
                    )) if close.error_code == NOT_HELD
                ),
                "{refused:?}"
            ),
        }
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_request_naming_another_size_than_it_signs_reads_nothing() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let published = PublishedBlobs::default();
        let blob_hash = published.insert(&team, "published");
        let server = BlobServer::new(published, db).with_secret_key(&secret);
        let (router, member, server_id) = serving(server).await;
        let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
        // The member signed one byte more than the blob holds, and the request then names
        // the exact length of the blob.
        let mut request = signed_request(
            &digest,
            "published".len() + 1,
            &signer_of(&secret),
            &member.id(),
        );
        request[32..40].copy_from_slice(&("published".len() as u64).to_be_bytes());
        let connection = member.connect(server_id, TEAM_BLOB_ALPN).await.unwrap();
        let (mut send, mut recv) = connection.open_bi().await.unwrap();
        send.write_all(&request).await.unwrap();
        send.finish().unwrap();
        // The serving device refuses it with an empty answer, or with its close code when
        // that arrives first, sending no byte either way.
        match recv.read_to_end(MAX_TEAM_BLOB_BYTES).await {
            Ok(answer) => assert!(answer.is_empty()),
            Err(refused) => assert!(
                matches!(
                    &refused,
                    iroh::endpoint::ReadToEndError::Read(ReadError::ConnectionLost(
                        ConnectionError::ApplicationClosed(close)
                    )) if close.error_code == NOT_HELD
                ),
                "{refused:?}"
            ),
        }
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
            fetch(
                &member,
                &signer_of(&secret),
                server_id,
                &blob_hash,
                blob.len()
            )
            .await
            .unwrap(),
            blob
        );
        for device in [&member, &second_endpoint] {
            let refused = fetch(
                device,
                &signer_of(&secret),
                server_id,
                &blob_hash,
                blob.len(),
            )
            .await
            .unwrap_err();
            assert!(refused.to_string().contains("does not hold"), "{refused}");
        }
        // ...while another member is still served.
        assert_eq!(
            fetch(
                &other,
                &signer_of(&other_secret),
                server_id,
                &blob_hash,
                blob.len()
            )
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
            let _ = fetch(
                &throwaway,
                &outsider(seed),
                server_id,
                &blob_hash,
                blob.len(),
            )
            .await;
        }
        // ...and the team member still gets the blob.
        assert_eq!(
            fetch(
                &member,
                &signer_of(&secret),
                server_id,
                &blob_hash,
                blob.len()
            )
            .await
            .unwrap(),
            blob
        );
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_blob_larger_than_a_share_is_served_once_per_window() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let published = PublishedBlobs::default();
        let blob = "x".repeat(1_024);
        let blob_hash = published.insert(&team, &blob);
        // Each signing identity's share of the window is smaller than the blob...
        let server = BlobServer::new(published, db)
            .with_secret_key(&secret)
            .with_response_budget(64 * blob.len(), blob.len() / 2);
        let (router, member, server_id) = serving(server).await;
        // ...yet the member still gets it once, then nothing more within the window.
        assert_eq!(
            fetch(
                &member,
                &signer_of(&secret),
                server_id,
                &blob_hash,
                blob.len()
            )
            .await
            .unwrap(),
            blob
        );
        let refused = fetch(
            &member,
            &signer_of(&secret),
            server_id,
            &blob_hash,
            blob.len(),
        )
        .await
        .unwrap_err();
        assert!(refused.to_string().contains("does not hold"), "{refused}");
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_union_past_two_growth_budgets_reaches_a_member() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let published = PublishedBlobs::default();
        // Two offline branches at the growth budget, plus the removals and incidents that
        // no write refuses, merge into a blob larger than both budgets together.
        let union = "x".repeat(2 * TEAM_BLOB_GROWTH_BUDGET_BYTES + 1);
        let blob_hash = published.insert(&team, &union);
        let server = BlobServer::new(published, db).with_secret_key(&secret);
        let (router, member, server_id) = serving(server).await;
        let fetched = fetch(
            &member,
            &signer_of(&secret),
            server_id,
            &blob_hash,
            union.len(),
        )
        .await
        .unwrap();
        assert_eq!(fetched.len(), union.len());
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_large_blob_read_slowly_is_served_past_the_request_deadline() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let published = PublishedBlobs::default();
        let blob = "x".repeat(2 * TEAM_BLOB_GROWTH_BUDGET_BYTES);
        let blob_hash = published.insert(&team, &blob);
        let server = BlobServer::new(published, db)
            .with_secret_key(&secret)
            .with_deadline(Duration::from_millis(300));
        let (router, member, server_id) = serving(server).await;
        let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
        let connection = member.connect(server_id, TEAM_BLOB_ALPN).await.unwrap();
        let (mut send, mut recv) = connection.open_bi().await.unwrap();
        send.write_all(&signed_request(
            &digest,
            blob.len(),
            &signer_of(&secret),
            &member.id(),
        ))
        .await
        .unwrap();
        send.finish().unwrap();
        // The member reads at eight MiB a second, as a slow relayed path would, so the
        // response lasts about two seconds, far past the request deadline.
        let pace = 8.0 * 1024.0 * 1024.0;
        let started = Instant::now();
        let mut received = 0;
        let mut buffer = vec![0u8; 256 * 1024];
        while let Some(read) = recv.read(&mut buffer).await.unwrap() {
            received += read;
            let due = Duration::from_secs_f64(received as f64 / pace);
            if let Some(ahead) = due.checked_sub(started.elapsed()) {
                tokio::time::sleep(ahead).await;
            }
        }
        assert_eq!(received, blob.len());
        connection.close(RESPONSE_READ, b"response read");
        router.shutdown().await.unwrap();
    }

    /// Reads every request, then never answers.
    #[derive(Debug)]
    struct StallingServer;

    impl ProtocolHandler for StallingServer {
        async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
            if let Ok((_send, mut recv)) = connection.accept_bi().await {
                let mut request = [0u8; REQUEST_BYTES];
                let _ = recv.read_exact(&mut request).await;
                let _ = connection.closed().await;
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_provider_that_stalls_is_dropped_after_the_grace_whatever_the_announced_size() {
        let (router, client, server) = serving(StallingServer).await;
        let fetched = tokio::time::timeout(
            Duration::from_secs(5),
            fetch_within(
                Duration::from_millis(300),
                &client,
                &outsider(1),
                server,
                &crypto::sha256_hex(b"stalled"),
                MAX_TEAM_BLOB_BYTES,
            ),
        )
        .await
        .expect("a provider sending nothing must be dropped once the grace ends");
        let error = fetched.unwrap_err();
        assert!(error.to_string().contains("Timed out"), "{error}");
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_blob_announced_larger_than_peers_fetch_is_refused_before_connecting() {
        let (client, _) = super::super::loopback_endpoint().await;
        let nowhere = iroh::SecretKey::from_bytes(&[3u8; 32]).public();
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            fetch(
                &client,
                &outsider(1),
                nowhere,
                &crypto::sha256_hex(b"any"),
                MAX_TEAM_BLOB_BYTES + 1,
            ),
        )
        .await
        .expect("the refusal needs no connection")
        .unwrap_err();
        assert!(error.to_string().contains("peers fetch"), "{error}");
    }

    #[tokio::test]
    async fn concurrent_requests_of_a_member_read_its_persisted_blob_once() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let (blob, blob_hash) = stored_blob(&db, &team).await;
        let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
        let server = BlobServer::new(PublishedBlobs::default(), db)
            .with_secret_key(&secret)
            .with_response_budget(64 * blob.len(), blob.len());
        let member = signer_of(&secret).verifying_key().to_bytes();
        // Requests of one member race for a blob this device no longer keeps in memory...
        let granted = tokio::join!(
            server.grant(&digest, blob.len(), member),
            server.grant(&digest, blob.len(), member),
            server.grant(&digest, blob.len(), member),
            server.grant(&digest, blob.len(), member),
        );
        let answered = [granted.0, granted.1, granted.2, granted.3]
            .into_iter()
            .filter(|grant| matches!(grant, Ok(Some(_))))
            .count();
        assert_eq!(answered, 1);
        // ...and only the one answered reads it from the database.
        assert_eq!(
            server.blob_loads.load(std::sync::atomic::Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn a_persisted_read_charges_the_window_before_it_loads() {
        let budget = parking_lot::Mutex::new(ResponseBudget::new(100, 100));
        let [first, second] = [[1; 32], [2; 32]];
        let read = PersistedRead::reserve(&budget, first, 100).expect("the window is unspent");
        // Another member's request sees the bytes of the read in flight as spent...
        assert!(PersistedRead::reserve(&budget, second, 100).is_none());
        // ...and they stay spent once that read ends unanswered, so that cancelling a read
        // cannot be repeated to hold the window at no cost.
        drop(read);
        assert!(PersistedRead::reserve(&budget, second, 100).is_none());
        assert_eq!(budget.lock().spent, 100);
    }

    #[test]
    fn a_persisted_read_spends_its_signer_share_before_it_loads() {
        let budget = parking_lot::Mutex::new(ResponseBudget::new(1000, 100));
        let signer = [1; 32];
        let _read = PersistedRead::reserve(&budget, signer, 100).expect("the share is unspent");
        // A published blob this signer asks for meanwhile finds its share spent.
        assert!(!budget.lock().take(signer, 10));
    }

    #[tokio::test]
    async fn a_persisted_read_in_flight_leaves_other_members_nothing_to_load() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let (blob, blob_hash) = stored_blob(&db, &team).await;
        let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
        let published = PublishedBlobs::default();
        let published_digest: Digest = hex::decode(published.insert(&team, "published"))
            .unwrap()
            .try_into()
            .unwrap();
        let server = BlobServer::new(published, db)
            .with_secret_key(&secret)
            .with_response_budget(blob.len(), blob.len());
        let member = signer_of(&secret).verifying_key().to_bytes();
        let loads = || server.blob_loads.load(std::sync::atomic::Ordering::Relaxed);
        // Another member's read of a blob that fills the window is in flight...
        let read = PersistedRead::reserve(&server.budget, [7; 32], blob.len()).unwrap();
        // ...so this member's request loads nothing, and a published blob goes unanswered too.
        let persisted = server.grant(&digest, blob.len(), member).await.unwrap();
        assert!(persisted.is_none());
        let cached = server
            .grant(&published_digest, "published".len(), member)
            .await
            .unwrap();
        assert!(cached.is_none());
        assert_eq!(loads(), 0);
        drop(read);
        // The next window answers the member with a single load.
        server.budget.lock().started -= RESPONSE_WINDOW;
        assert_eq!(
            server
                .grant(&digest, blob.len(), member)
                .await
                .unwrap()
                .as_deref(),
            Some(blob.as_str())
        );
        assert_eq!(loads(), 1);
    }

    #[tokio::test]
    async fn a_refused_request_reads_no_persisted_blob() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let (blob, blob_hash) = stored_blob(&db, &team).await;
        let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
        let server = BlobServer::new(PublishedBlobs::default(), db)
            .with_secret_key(&secret)
            .with_response_budget(64 * blob.len(), blob.len());
        let loads = || server.blob_loads.load(std::sync::atomic::Ordering::Relaxed);
        // A valid signature from a key the team does not know reads nothing from disk...
        let outsider = outsider(9).verifying_key().to_bytes();
        assert!(
            server
                .grant(&digest, blob.len(), outsider)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(loads(), 0);
        // ...a member reads the blob once...
        let member = signer_of(&secret).verifying_key().to_bytes();
        assert_eq!(
            server
                .grant(&digest, blob.len(), member)
                .await
                .unwrap()
                .as_deref(),
            Some(blob.as_str())
        );
        assert_eq!(loads(), 1);
        // ...and once its share is spent, its next request reads nothing either.
        assert!(
            server
                .grant(&digest, blob.len(), member)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(loads(), 1);
    }

    #[tokio::test]
    async fn concurrent_requests_read_a_changed_copy_for_its_members_once() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let (blob, blob_hash) = stored_blob(&db, &team).await;
        let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
        let server = BlobServer::new(PublishedBlobs::default(), db)
            .with_secret_key(&secret)
            .with_response_budget(64 * blob.len(), blob.len());
        // Keys the team does not know race for a blob this device has just stored...
        let [first, second, third, fourth] =
            [1, 2, 3, 4].map(|seed| outsider(seed).verifying_key().to_bytes());
        let granted = tokio::join!(
            server.grant(&digest, blob.len(), first),
            server.grant(&digest, blob.len(), second),
            server.grant(&digest, blob.len(), third),
            server.grant(&digest, blob.len(), fourth),
        );
        assert!(
            [granted.0, granted.1, granted.2, granted.3]
                .into_iter()
                .all(|grant| matches!(grant, Ok(None)))
        );
        // ...and only one of them reads the stored copy to learn its members.
        assert_eq!(
            server
                .member_reads
                .load(std::sync::atomic::Ordering::Relaxed),
            1
        );
    }

    #[tokio::test]
    async fn a_copy_this_device_cannot_decrypt_is_not_read_for_its_members() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let (blob, blob_hash) = stored_blob(&db, &team).await;
        sqlx::query("UPDATE teams SET trusted_genesis_hash = NULL WHERE id = ?")
            .bind(&team)
            .execute(&db)
            .await
            .unwrap();
        let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
        let server = BlobServer::new(PublishedBlobs::default(), db)
            .with_secret_key(&secret)
            .with_response_budget(64 * blob.len(), blob.len());
        let member = signer_of(&secret).verifying_key().to_bytes();
        // A team without its anchor admits no one, request after request...
        for _ in 0..2 {
            assert!(
                server
                    .grant(&digest, blob.len(), member)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        // ...without its stored copy ever being read.
        assert_eq!(
            server
                .member_reads
                .load(std::sync::atomic::Ordering::Relaxed),
            0
        );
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
        let refused = fetch(
            &first_device,
            &signer_of(&secret),
            server_id,
            &blob_hash,
            "tombstone".len(),
        )
        .await
        .unwrap_err();
        assert!(refused.to_string().contains("does not hold"), "{refused}");
        // ...while every device of the removed member signs with its identity and gets the
        // tombstone, however many of them already read it.
        assert_eq!(
            fetch(
                &first_device,
                &removed,
                server_id,
                &blob_hash,
                "tombstone".len()
            )
            .await
            .unwrap(),
            "tombstone"
        );
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(
                fetch(
                    &second_device,
                    &removed,
                    server_id,
                    &blob_hash,
                    "tombstone".len()
                )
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

    #[test]
    fn every_tombstone_within_its_retention_stays_servable() {
        let published = PublishedBlobs::default();
        let removals = 100;
        for removal in 0..removals {
            published.insert_tombstone("team", &format!("tombstone {removal}"), 2, [1u8; 32]);
        }
        assert_eq!(published.pending_tombstones("team").len(), removals);
        for removal in 0..removals {
            let digest = crypto::sha256(format!("tombstone {removal}").as_bytes());
            assert!(matches!(
                published.find(&digest),
                Some(Servable::Tombstone { .. })
            ));
        }
    }

    #[test]
    fn tombstones_are_announced_again_in_the_order_they_were_held() {
        let published = PublishedBlobs::default();
        let recorded = Instant::now();
        // Removals held one after another, whatever expiry the clock gave them...
        for removal in 0..16u64 {
            published.hold_tombstone(
                "team",
                &format!("tombstone {removal}"),
                2,
                [1u8; 32],
                recorded + TOMBSTONE_RETENTION - Duration::from_secs(removal),
            );
        }
        // ...go out in that order, so that the latest removal takes the highest sequence.
        let announced: Vec<_> = published
            .pending_tombstones("team")
            .into_iter()
            .map(|tombstone| tombstone.blob_hash)
            .collect();
        let held_order: Vec<_> = (0..16)
            .map(|removal| crypto::sha256_hex(format!("tombstone {removal}").as_bytes()))
            .collect();
        assert_eq!(announced, held_order);
    }

    #[tokio::test]
    async fn tombstones_keep_the_order_of_their_removals_across_a_restart_whatever_the_clock() {
        let (db, _secret, team, _) = shared_tests::setup().await;
        let recipient = crypto::verifying_key_to_base64(
            &signer_of(&crypto::test_helpers::generate_secret_key()).verifying_key(),
        );
        let now = chrono::Utc::now();
        // Removals recorded one after another while the wall clock steps back a minute before
        // each, so that every later removal reads an earlier expiry.
        let removals: Vec<_> = (0..16)
            .map(|removal| format!("removal {removal}"))
            .collect();
        for (steps_back, blob) in (0..).zip(&removals) {
            sqlx::query(
                "INSERT INTO team_tombstones (blob_hash, team_id, recipient, blob, version, expires_at) VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(crypto::sha256_hex(blob.as_bytes()))
            .bind(&team)
            .bind(&recipient)
            .bind(blob)
            .bind(2_i64)
            .bind(tombstone_expiry(now - chrono::Duration::minutes(steps_back)))
            .execute(&db)
            .await
            .unwrap();
        }
        // After a restart, the tombstones come back from the table...
        let published = PublishedBlobs::default();
        published.load_tombstones(&db).await.unwrap();
        let announced: Vec<_> = published
            .pending_tombstones(&team)
            .into_iter()
            .map(|tombstone| tombstone.blob_hash)
            .collect();
        // ...and go out in the order their removals recorded them.
        let recorded: Vec<_> = removals
            .iter()
            .map(|blob| crypto::sha256_hex(blob.as_bytes()))
            .collect();
        assert_eq!(announced, recorded);
    }

    #[tokio::test]
    async fn loading_tombstones_after_a_later_one_was_held_keeps_the_order_of_removals() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let teams = TeamService::with_key(db.clone(), secret);
        let mut removed = Vec::new();
        for name in ["First", "Second"] {
            let member_secret = crypto::test_helpers::generate_secret_key();
            let member_key = crypto::test_helpers::get_public_key(&member_secret);
            let identity =
                crypto::verifying_key_to_base64(&signer_of(&member_secret).verifying_key());
            teams
                .add_member(&team, &member_key, &identity, name, TeamRole::Member)
                .await
                .unwrap();
            removed.push(member_key);
        }
        for member_key in &removed {
            teams.remove_member(&team, member_key).await.unwrap();
        }
        let recorded = TeamRepository::new(db.clone())
            .pending_tombstones(&chrono::Utc::now().to_rfc3339())
            .await
            .unwrap();
        assert_eq!(recorded.len(), 2);
        // The later removal's tombstone is held before the recorded ones load, as when it is
        // published after the load at startup failed...
        let published = PublishedBlobs::default();
        let later = &recorded[1];
        published.insert_tombstone(
            &team,
            &later.blob,
            later.version as u64,
            crypto::verifying_key_from_base64(&later.recipient)
                .unwrap()
                .to_bytes(),
        );
        published.load_tombstones(&db).await.unwrap();
        // ...and they are still announced in the order the removals recorded them.
        let announced: Vec<_> = published
            .pending_tombstones(&team)
            .into_iter()
            .map(|tombstone| tombstone.blob_hash)
            .collect();
        let removals: Vec<_> = recorded
            .iter()
            .map(|row| crypto::sha256_hex(row.blob.as_bytes()))
            .collect();
        assert_eq!(announced, removals);
    }

    #[tokio::test]
    async fn a_tombstone_held_after_the_records_were_read_goes_after_them() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let teams = TeamService::with_key(db.clone(), secret);
        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_key = crypto::test_helpers::get_public_key(&member_secret);
        let identity = crypto::verifying_key_to_base64(&signer_of(&member_secret).verifying_key());
        teams
            .add_member(&team, &member_key, &identity, "Member", TeamRole::Member)
            .await
            .unwrap();
        teams.remove_member(&team, &member_key).await.unwrap();
        // A removal the load did not read the record of has published its tombstone already...
        let published = PublishedBlobs::default();
        let later = published.insert_tombstone(&team, "later removal", 9, [5; 32]);
        published.load_tombstones(&db).await.unwrap();
        // ...and it still goes out after the removal recorded before it.
        let announced: Vec<_> = published
            .pending_tombstones(&team)
            .into_iter()
            .map(|tombstone| tombstone.blob_hash)
            .collect();
        assert_eq!(announced.len(), 2);
        assert_eq!(announced[1], later);
    }

    #[tokio::test]
    async fn loading_the_recorded_tombstones_again_adds_only_the_new_ones() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let teams = TeamService::with_key(db.clone(), secret);
        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_key = crypto::test_helpers::get_public_key(&member_secret);
        let member_identity = crypto::verifying_key_to_base64(
            &TeamService::signing_keypair_from_secret(&member_secret)
                .unwrap()
                .verifying_key(),
        );
        teams
            .add_member(
                &team,
                &member_key,
                &member_identity,
                "Member",
                TeamRole::Member,
            )
            .await
            .unwrap();
        let published = PublishedBlobs::default();
        assert!(published.load_tombstones(&db).await.unwrap().is_empty());
        // A removal recorded after a load is served by the next one, which reports its team
        // once...
        teams.remove_member(&team, &member_key).await.unwrap();
        assert_eq!(
            published.load_tombstones(&db).await.unwrap(),
            std::slice::from_ref(&team)
        );
        // ...and a load that adds nothing reports no team.
        assert!(published.load_tombstones(&db).await.unwrap().is_empty());
        assert_eq!(published.pending_tombstones(&team).len(), 1);
    }

    /// Requests `blob_hash` from `server` one byte short of its `len`, and returns the
    /// answer with the blob bytes `server` answered and the persisted blobs it read.
    async fn request_one_byte_short(
        server: &Arc<BlobServer>,
        signer: &SigningKey,
        blob_hash: &str,
        len: usize,
    ) -> (Result<String>, usize, usize) {
        let (router, client, server_id) = serving(Arc::clone(server)).await;
        let answer = fetch(&client, signer, server_id, blob_hash, len - 1).await;
        router.shutdown().await.unwrap();
        let loads = server.blob_loads.load(std::sync::atomic::Ordering::Relaxed);
        (answer, server.answered_bytes(), loads)
    }

    #[tokio::test]
    async fn a_published_blob_under_a_wrong_size_is_refused_without_charge() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let published = PublishedBlobs::default();
        let blob_hash = published.insert(&team, "published");
        let server = Arc::new(BlobServer::new(published, db).with_secret_key(&secret));
        let (answer, answered, loads) =
            request_one_byte_short(&server, &signer_of(&secret), &blob_hash, "published".len())
                .await;
        assert_eq!((answered, loads), (0, 0));
        let refused = answer.unwrap_err();
        assert!(refused.to_string().contains("does not hold"), "{refused}");
    }

    #[tokio::test]
    async fn a_tombstone_under_a_wrong_size_is_refused_without_charge() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let removed = signer_of(&crypto::test_helpers::generate_secret_key());
        let published = PublishedBlobs::default();
        let blob_hash =
            published.insert_tombstone(&team, "tombstone", 3, removed.verifying_key().to_bytes());
        let server = Arc::new(BlobServer::new(published, db).with_secret_key(&secret));
        let (answer, answered, loads) =
            request_one_byte_short(&server, &removed, &blob_hash, "tombstone".len()).await;
        assert_eq!((answered, loads), (0, 0));
        let refused = answer.unwrap_err();
        assert!(refused.to_string().contains("does not hold"), "{refused}");
    }

    #[tokio::test]
    async fn a_refused_request_is_closed_promptly_although_its_peer_keeps_the_connection() {
        let (db, secret, _, _) = shared_tests::setup().await;
        let server = BlobServer::new(PublishedBlobs::default(), db).with_secret_key(&secret);
        let (router, client, server_id) = serving(server).await;
        let connection = client.connect(server_id, TEAM_BLOB_ALPN).await.unwrap();
        let (mut send, _recv) = connection.open_bi().await.unwrap();
        // A complete request, signed by a key no team knows, for a digest nobody serves...
        send.write_all(&signed_request(&[9; 32], 64, &outsider(3), &client.id()))
            .await
            .unwrap();
        send.finish().unwrap();
        // ...is answered and closed by the serving device within its short wait, without
        // waiting for this peer to close it.
        let closed = tokio::time::timeout(Duration::from_secs(5), connection.closed())
            .await
            .expect("the refused request lingers");
        assert!(
            matches!(&closed, ConnectionError::ApplicationClosed(close) if close.error_code == NOT_HELD),
            "{closed:?}"
        );
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_persisted_blob_under_a_wrong_size_is_refused_without_charge_or_read() {
        let (db, secret, team, _) = shared_tests::setup().await;
        let (blob, blob_hash) = stored_blob(&db, &team).await;
        let server =
            Arc::new(BlobServer::new(PublishedBlobs::default(), db).with_secret_key(&secret));
        let (answer, answered, loads) =
            request_one_byte_short(&server, &signer_of(&secret), &blob_hash, blob.len()).await;
        assert_eq!((answered, loads), (0, 0));
        let refused = answer.unwrap_err();
        assert!(refused.to_string().contains("does not hold"), "{refused}");
    }
}
