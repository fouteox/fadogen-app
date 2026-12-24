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
use iroh_gossip::GossipSender;
use sqlx::SqlitePool;

use super::announcement_sequence::AnnouncementSequence;
use super::protocol::{
    AnnouncedBlob, MAX_TEAM_BLOB_BYTES, SyncMessage, TEAM_BLOB_GROWTH_BUDGET_BYTES, peers_fetch,
};
use crate::domain::teams::error::{Result, TeamError};
use crate::domain::teams::repository::TeamRepository;
use crate::domain::teams::{control, crypto, envelope};

mod announce;
mod authorization;
mod budget;
mod client;
mod published;
mod request_auth;
mod transport;

pub use client::fetch;
use request_auth::{signed_request, verify_request};

pub const TEAM_BLOB_ALPN: &[u8] = b"fadogen/team-blob/1";

/// Time a fetch gets to connect and get an answer going, and a serving device to receive
/// a request.
pub(super) const FETCH_TIMEOUT: Duration = Duration::from_secs(30);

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

/// The reading of a persisted blob reserved for one signer, its bytes already spent, and
/// released when dropped. The request holds it until it returns, so that the concurrent
/// requests of one signer read the database once.
struct PersistedRead<'a> {
    budget: &'a parking_lot::Mutex<ResponseBudget>,
    signer: Signer,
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

/// Time a transfer of `len` bytes takes at [`MIN_TRANSFER_BYTES_PER_SECOND`].
fn transfer_time(len: usize) -> Duration {
    Duration::from_secs(len.div_ceil(MIN_TRANSFER_BYTES_PER_SECOND) as u64)
}

#[cfg(test)]
mod tests;
