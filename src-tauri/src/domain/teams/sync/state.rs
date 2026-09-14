//! Long-lived sync state for the P2P layer.

use std::collections::HashMap;
use std::sync::Arc;

use iroh::Endpoint;
use iroh::protocol::Router;
use iroh_gossip::api::GossipSender;
use iroh_gossip::net::Gossip;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use super::super::invite::{InviteHandler, PendingInvitations};
use super::blob_transfer::PublishedBlobs;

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
    /// Version of the blob each team stores, which its re-announcements carry and check to
    /// skip a blob replaced meanwhile.
    pub(super) blob_versions: Arc<RwLock<HashMap<String, u64>>>,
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
