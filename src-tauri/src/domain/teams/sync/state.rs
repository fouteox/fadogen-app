//! Long-lived sync state for the P2P layer.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use iroh::Endpoint;
use iroh::protocol::Router;
use iroh_gossip::api::GossipSender;
use iroh_gossip::net::Gossip;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use super::super::invite::{InviteHandler, PendingInvitations};
use super::blob_transfer::PublishedBlobs;

/// Blobs of one team whose signed version a device records, the oldest recorded forgotten
/// first: enough for the stored blob and for the blobs of the commands still announcing
/// when a newer one is recorded.
const SIGNED_VERSIONS_PER_TEAM: usize = 8;

/// The versions the recent blobs of each team sign, by team.
pub type BlobVersions = Arc<RwLock<HashMap<String, SignedVersions>>>;

/// The versions the recent blobs of one team sign, by the SHA-256 hex digest of each blob.
/// A digest names the exact bytes of a blob, and so the version they sign, so that no
/// record goes stale when another blob replaces that one.
#[derive(Debug, Default)]
pub struct SignedVersions(VecDeque<(String, u64)>);

impl SignedVersions {
    /// Records that the blob whose digest is `blob_hash` signs `version`.
    pub fn record(&mut self, blob_hash: String, version: u64) {
        self.0.retain(|(held, _)| *held != blob_hash);
        self.0.push_back((blob_hash, version));
        if self.0.len() > SIGNED_VERSIONS_PER_TEAM {
            self.0.pop_front();
        }
    }

    /// The version the blob whose digest is `blob_hash` signs, when recorded.
    pub fn of(&self, blob_hash: &str) -> Option<u64> {
        self.0
            .iter()
            .find(|(held, _)| held == blob_hash)
            .map(|(_, version)| *version)
    }
}

/// Global sync state, managed as `Option<SyncState>` in AppState.
pub struct SyncState {
    pub(super) endpoint: Endpoint,
    pub(super) gossip: Gossip,
    pub(super) router: Router,
    /// Team blobs this device announced recently, served to the peers fetching them.
    pub(super) published: PublishedBlobs,
    /// Bounds the blob fetches this device runs at once, across its teams.
    pub(super) fetch_gate: Arc<super::fetch_gate::FetchGate>,
    /// Orders the team blob announcements of this device.
    pub(super) announcement_sequence: Arc<super::announcement_sequence::AnnouncementSequence>,
    pub(super) topics: Arc<RwLock<HashMap<String, TeamTopicHandle>>>,
    /// The versions the recent blobs of each team sign, by digest, which a re-announcement
    /// of the stored blob carries.
    pub(super) blob_versions: BlobVersions,
    pub(super) invite: InviteHandler,
    pub(super) cancel: CancellationToken,
    /// Personal topic handle for cross-device sync.
    pub(super) personal_topic: Arc<RwLock<Option<PersonalTopicHandle>>>,
    /// In-memory personal blob version counter.
    pub(super) personal_version: Arc<RwLock<u64>>,
    /// Known device NodeIds for personal topic bootstrap.
    pub(super) known_device_ids: Arc<RwLock<Vec<String>>>,
}

impl SyncState {
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn endpoint_clone(&self) -> Endpoint {
        self.endpoint.clone()
    }

    pub fn pending_invitations(&self) -> &PendingInvitations {
        &self.invite.pending
    }

    pub async fn is_team_subscribed(&self, team_id: &str) -> bool {
        self.topics.read().await.contains_key(team_id)
    }
}

/// Per-team gossip topic handle.
pub struct TeamTopicHandle {
    /// Sender half for broadcasting messages (clonable).
    pub(super) sender: GossipSender,
    /// Token to cancel this team's listener task.
    pub(super) cancel: CancellationToken,
}

/// Personal gossip topic handle for cross-device sync.
pub struct PersonalTopicHandle {
    /// Sender half for broadcasting personal blobs.
    pub(super) sender: GossipSender,
    /// Token to cancel the personal listener task.
    pub(super) cancel: CancellationToken,
}
