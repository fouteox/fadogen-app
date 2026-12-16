//! Background task for gossip event loop per team.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed25519_dalek::SigningKey;
use futures_lite::StreamExt;
use iroh::{Endpoint, EndpointId};
use iroh_gossip::{Event, GossipReceiver, GossipSender};
use tokio::sync::Notify;
use tokio::sync::RwLock;
use tokio::task::{AbortHandle, JoinError, JoinSet};
use tokio_util::sync::CancellationToken;

use super::announcement_sequence::AnnouncementSequence;
use super::blob_transfer::{self, Announcer, PublishedBlobs};
use super::fetch_gate::FetchGate;
use super::fetch_queue::{Fetch, FetchQueue, Identity, Kind, Offer, Origin, Outcome, Seen, Ticket};
use super::peers::PeerRepository;
use super::protocol::SyncMessage;
use super::state::{BlobVersions, TeamTopicHandle};
use crate::domain::teams::control;
use crate::domain::teams::control::audit::AuditRecord;
use crate::domain::teams::crdt::{self, Causality};
use crate::domain::teams::error::TeamError;
use crate::domain::teams::model::TeamMember;
use crate::domain::teams::service::TeamService;
use crate::domain::teams::{crypto, envelope, repository::TeamRepository};
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

mod announce;
mod apply;
mod decision;
mod eviction;
mod fetch;
mod merge;
mod reconcile;

use announce::{TombstoneRounds, push_current_blob};
pub(crate) use eviction::{EVICTION_GRACE_DAYS, eviction_purge_cutoff};
use fetch::Fetcher;

/// All context needed to run a team's gossip listener.
pub struct ListenerContext {
    pub emitter: EventEmitter,
    /// Fetches announced blobs and names this device in its own announcements.
    pub endpoint: Endpoint,
    /// Blobs this device serves, extended by every announcement it publishes.
    pub published: PublishedBlobs,
    /// Bounds the blob fetches this device runs at once, across its teams.
    pub fetch_gate: Arc<FetchGate>,
    /// Orders the announcements of this device.
    pub announcement_sequence: Arc<AnnouncementSequence>,
    pub team_repo: TeamRepository,
    pub peer_repo: PeerRepository,
    pub team_id: String,
    pub secret_key: String,
    pub blob_versions: BlobVersions,
    pub sender: GossipSender,
    pub receiver: GossipReceiver,
    pub cancel: CancellationToken,
    /// Shared topic handles map for self-cleanup on eviction.
    pub topics: Arc<RwLock<HashMap<String, TeamTopicHandle>>>,
}

/// Borrowed references shared by event handlers within a single listener task.
struct HandlerCtx<'a> {
    emitter: &'a EventEmitter,
    endpoint: &'a Endpoint,
    published: &'a PublishedBlobs,
    fetch_gate: &'a Arc<FetchGate>,
    /// Orders the announcements of this device.
    sequence: &'a AnnouncementSequence,
    team_repo: &'a TeamRepository,
    peer_repo: &'a PeerRepository,
    team_id: &'a str,
    secret_key: &'a str,
    /// Signs the announcements and blob requests of this device as its member.
    signer: &'a SigningKey,
    /// Base64 signing identity of the member of this device.
    own_identity: &'a str,
    blob_versions: &'a BlobVersions,
    sender: &'a GossipSender,
    topics: &'a Arc<RwLock<HashMap<String, TeamTopicHandle>>>,
    /// Asks the task announcing the tombstones of the team for another round.
    tombstone_rounds: &'a Notify,
}

impl HandlerCtx<'_> {
    /// Announces blobs on the team's topic as this device.
    fn announcer(&self) -> Announcer<'_> {
        Announcer {
            team_id: self.team_id,
            sender: self.sender,
            published: self.published,
            provider: self.endpoint.id(),
            signer: self.signer,
            sequence: self.sequence,
            versions: self.blob_versions,
        }
    }
}

/// Spawns a background task that processes gossip events for a team.
pub fn spawn_team_listener(ctx: ListenerContext) {
    let ListenerContext {
        emitter,
        endpoint,
        published,
        fetch_gate,
        announcement_sequence,
        team_repo,
        peer_repo,
        team_id,
        secret_key,
        blob_versions,
        sender,
        mut receiver,
        cancel,
        topics,
    } = ctx;

    tokio::spawn(async move {
        let signer = match TeamService::signing_keypair_from_secret(&secret_key) {
            Ok(signer) => signer,
            Err(e) => {
                log::error!("[Sync] No signing identity for team {}: {}", team_id, e);
                return;
            }
        };
        let own_identity = crypto::verifying_key_to_base64(&signer.verifying_key());
        // Tombstone rounds run beside the event loop, which only asks for them, so that a
        // round waiting for the turn of the team, or broadcasting many tombstones, never
        // keeps announcements or completed fetches waiting. The task stops with this loop.
        let tombstone_rounds = Arc::new(Notify::new());
        let rounds_stop = cancel.child_token();
        let _stop_rounds_on_exit = rounds_stop.clone().drop_guard();
        tokio::spawn(
            TombstoneRounds {
                team_id: team_id.clone(),
                sender: sender.clone(),
                published: published.clone(),
                provider: endpoint.id(),
                signer: signer.clone(),
                sequence: Arc::clone(&announcement_sequence),
                versions: blob_versions.clone(),
            }
            .run(Arc::clone(&tombstone_rounds), rounds_stop),
        );
        let hctx = HandlerCtx {
            emitter: &emitter,
            endpoint: &endpoint,
            published: &published,
            fetch_gate: &fetch_gate,
            sequence: &announcement_sequence,
            team_repo: &team_repo,
            peer_repo: &peer_repo,
            team_id: &team_id,
            secret_key: &secret_key,
            signer: &signer,
            own_identity: &own_identity,
            blob_versions: &blob_versions,
            sender: &sender,
            topics: &topics,
            tombstone_rounds: &tombstone_rounds,
        };
        let mut fetcher = Fetcher::default();

        loop {
            let due = fetcher.queue.next_due();
            tokio::select! {
                _ = cancel.cancelled() => {
                    log::info!("[Sync] Listener cancelled for team {}", team_id);
                    break;
                }
                event = receiver.try_next() => {
                    match event {
                        Ok(Some(event)) => {
                            handle_event(&hctx, &mut fetcher, event).await;
                        }
                        Ok(None) => {
                            log::info!("[Sync] Gossip stream ended for team {}", team_id);
                            break;
                        }
                        Err(e) => {
                            log::error!("[Sync] Gossip stream error for team {}: {}", team_id, e);
                            break;
                        }
                    }
                }
                Some(joined) = fetcher.running.join_next_with_id(), if !fetcher.running.is_empty() => {
                    fetcher.complete(&hctx, joined).await;
                }
                () = sleep_until(due), if due.is_some() => {}
            }
            fetcher.start(&hctx).await;
        }
    });
}

async fn handle_event(ctx: &HandlerCtx<'_>, fetcher: &mut Fetcher, event: Event) {
    match event {
        Event::Received(message) => {
            log::info!(
                "[Sync] Received gossip message for team {} ({} bytes)",
                ctx.team_id,
                message.content.len()
            );
            if let Err(e) = fetcher
                .offer(ctx, &message.content, message.delivered_from)
                .await
            {
                log::warn!(
                    "[Sync] Failed to take an announcement for team {}: {}",
                    ctx.team_id,
                    e
                );
            }
        }
        Event::NeighborUp(node_id) => {
            log::info!(
                "[Sync] Peer connected for team {}: {}",
                ctx.team_id,
                node_id
            );
            if let Err(e) = ctx
                .peer_repo
                .upsert_peer(ctx.team_id, &node_id.to_string())
                .await
            {
                log::warn!(
                    "[Sync] Failed to upsert peer for team {}: {}",
                    ctx.team_id,
                    e
                );
            }
            ctx.emitter.emit_serialized(
                events::TEAM_PEER_CONNECTED,
                &typed_events::TeamPeerConnected {
                    team_id: ctx.team_id.to_string(),
                    node_id: node_id.to_string(),
                },
            );
            push_current_blob(ctx).await;
            ctx.tombstone_rounds.notify_one();
        }
        Event::NeighborDown(node_id) => {
            log::info!(
                "[Sync] Peer disconnected for team {}: {}",
                ctx.team_id,
                node_id
            );
            ctx.emitter.emit_serialized(
                events::TEAM_PEER_DISCONNECTED,
                &typed_events::TeamPeerDisconnected {
                    team_id: ctx.team_id.to_string(),
                    node_id: node_id.to_string(),
                },
            );
        }
        Event::Lagged => {
            log::warn!(
                "[Sync] Lagged on team {}, some messages may have been missed",
                ctx.team_id
            );
            push_current_blob(ctx).await;
            ctx.tombstone_rounds.notify_one();
        }
        _ => {}
    }
}

/// A team blob fetched after its announcement, matching the announced digest.
struct ReceivedBlob {
    blob: String,
    version: u64,
    blob_hash: String,
    /// The signing identity that announced it.
    announcer: Identity,
}

/// Sleeps until `due`, or for an hour when nothing is due.
fn sleep_until(due: Option<Instant>) -> tokio::time::Sleep {
    let due = due.unwrap_or_else(|| Instant::now() + Duration::from_secs(60 * 60));
    tokio::time::sleep_until(tokio::time::Instant::from_std(due))
}

#[cfg(test)]
mod tests;
