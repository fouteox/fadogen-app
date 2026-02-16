//! Long-lived sync state for the P2P layer.

use std::collections::HashMap;
use std::sync::Arc;

use iroh::address_lookup::memory::MemoryLookup;
use iroh::protocol::Router;
use iroh::Endpoint;
use iroh_gossip::api::GossipSender;
use iroh_gossip::net::Gossip;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use super::super::invite::{InviteHandler, PendingInvitations};

/// Global sync state, managed as `Option<SyncState>` in AppState.
pub struct SyncState {
    pub(super) endpoint: Endpoint,
    pub(super) gossip: Gossip,
    pub(super) router: Router,
    pub(super) memory_lookup: MemoryLookup,
    pub(super) topics: Arc<RwLock<HashMap<String, TeamTopicHandle>>>,
    /// In-memory blob version counter per team (anti-replay without DB).
    pub(super) blob_versions: Arc<RwLock<HashMap<String, u64>>>,
    pub(super) invite: InviteHandler,
    pub(super) cancel: CancellationToken,
}

impl SyncState {
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn endpoint_clone(&self) -> Endpoint {
        self.endpoint.clone()
    }

    pub fn memory_lookup(&self) -> &MemoryLookup {
        &self.memory_lookup
    }

    pub fn pending_invitations(&self) -> &PendingInvitations {
        &self.invite.pending
    }

    pub async fn is_team_subscribed(&self, team_id: &str) -> bool {
        self.topics.read().await.contains_key(team_id)
    }

    pub async fn set_blob_version(&self, team_id: &str, version: u64) {
        self.blob_versions.write().await.insert(team_id.to_string(), version);
    }
}

/// Per-team gossip topic handle.
pub struct TeamTopicHandle {
    /// Sender half for broadcasting messages (clonable).
    pub(super) sender: GossipSender,
    /// Token to cancel this team's listener task.
    pub(super) cancel: CancellationToken,
}
