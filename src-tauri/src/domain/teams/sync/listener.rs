//! Background task for gossip event loop per team.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed25519_dalek::SigningKey;
use futures_lite::StreamExt;
use iroh::{Endpoint, EndpointId};
use iroh_gossip::api::{Event, GossipReceiver, GossipSender};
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

/// What a fetch running beside the event loop returns: the fetch, and the blob it got.
type Fetched = (Fetch, crate::domain::teams::error::Result<String>);

/// Signing identities of the members of the stored copy, with the digest of the stored
/// blob they were read from.
#[derive(Default)]
struct StoredMembers {
    read_from: Option<String>,
    identities: HashSet<Identity>,
}

/// The fetches of a team's listener: announcements waiting in their lanes, and the fetches
/// running beside the event loop.
#[derive(Default)]
struct Fetcher {
    queue: FetchQueue,
    running: JoinSet<Fetched>,
    /// How to abort each running fetch.
    handles: HashMap<Ticket, AbortHandle>,
    members: StoredMembers,
}

impl Fetcher {
    /// Takes an announcement into its lane, reading nothing but the local database: fetches
    /// run beside the event loop, so an announcer whose provider stalls holds up its own
    /// lane alone.
    async fn offer(
        &mut self,
        ctx: &HandlerCtx<'_>,
        content: &[u8],
        delivered_from: EndpointId,
    ) -> crate::domain::teams::error::Result<()> {
        let announcement: SyncMessage = serde_json::from_slice(content)
            .map_err(|e| TeamError::Sync(format!("Invalid sync message: {e}")))?;

        // 1. Only an announcement signed for this team counts.
        let Some(signer) = announcement.verified_signer(ctx.team_id) else {
            log::debug!(
                "[Sync] Ignoring an announcement not signed for team {}",
                ctx.team_id
            );
            return Ok(());
        };
        // 2. A removal tombstone announced for another member is not ours to fetch.
        if !announcement.is_for(ctx.own_identity) {
            return Ok(());
        }
        // 3. Nor is a blob larger than peers fetch.
        let Some(size) = usize::try_from(announcement.size)
            .ok()
            .filter(|size| super::protocol::peers_fetch(*size))
        else {
            log::debug!(
                "[Sync] Ignoring the announcement of a {}-byte blob for team {}",
                announcement.size,
                ctx.team_id
            );
            return Ok(());
        };
        // 4. Nor is an announcement whose digest or provider does not parse.
        let (Some(_), Some(provider)) = (announcement.digest(), announcement.provider_id()) else {
            log::debug!(
                "[Sync] Ignoring a malformed announcement for team {}",
                ctx.team_id
            );
            return Ok(());
        };
        let origin = Origin {
            identity: signer.to_bytes(),
            kind: if announcement.recipient.is_some() {
                Kind::Tombstone
            } else {
                Kind::TeamBlob
            },
            provider,
        };
        let stored_hash = ctx.team_repo.get_blob_hash(ctx.team_id).await?;
        self.refresh_members(ctx, stored_hash.clone()).await?;
        let member = is_member(ctx, &self.members, &origin.identity);

        // 5. A blob already stored needs no fetch, and settles what its provider announced
        //    before it.
        if stored_hash.as_deref() == Some(announcement.blob_hash.as_str()) {
            let seen = Seen {
                sequence: announcement.sequence,
                blob_hash: announcement.blob_hash,
            };
            let left = self.queue.settle_stored(origin, seen, Instant::now());
            self.abort(left);
            return Ok(());
        }

        // 6. Its lane depends on whether the stored copy lists the announcer.
        let offer = Offer {
            sequence: announcement.sequence,
            version: announcement.version,
            sources: sources(ctx, provider, delivered_from),
            blob_hash: announcement.blob_hash,
            size,
        };
        let cancelled = self.queue.offer(origin, member, offer, Instant::now());
        self.abort(cancelled);
        Ok(())
    }

    /// Aborts the running fetches of `tickets`, whose announcements left their lanes.
    fn abort(&mut self, tickets: Vec<Ticket>) {
        for ticket in tickets {
            if let Some(handle) = self.handles.remove(&ticket) {
                handle.abort();
            }
        }
    }

    /// Reads the members of the stored copy again once its blob changed, and moves the
    /// waiting announcements to the lanes their identities now belong to.
    async fn refresh_members(
        &mut self,
        ctx: &HandlerCtx<'_>,
        stored_hash: Option<String>,
    ) -> crate::domain::teams::error::Result<()> {
        if let Some(members) = self.read_members(ctx, stored_hash).await? {
            self.adopt_members(ctx, members);
        }
        Ok(())
    }

    /// The members of the stored copy whose blob has the digest `stored_hash`, unless they
    /// were read from that blob already.
    async fn read_members(
        &self,
        ctx: &HandlerCtx<'_>,
        stored_hash: Option<String>,
    ) -> crate::domain::teams::error::Result<Option<StoredMembers>> {
        if self.members.read_from == stored_hash {
            return Ok(None);
        }
        let blob = ctx.team_repo.get_blob(ctx.team_id).await?;
        let genesis = ctx.team_repo.get_trusted_genesis_hash(ctx.team_id).await?;
        let identities = match (blob, genesis) {
            (Some(blob), Some(genesis)) => {
                blob_transfer::member_identities(&blob, ctx.secret_key, &genesis)
            }
            _ => HashSet::new(),
        };
        Ok(Some(StoredMembers {
            read_from: stored_hash,
            identities,
        }))
    }

    /// Takes `members` as the members of the stored copy, and moves the waiting
    /// announcements to the lanes their identities now belong to.
    fn adopt_members(&mut self, ctx: &HandlerCtx<'_>, members: StoredMembers) {
        self.members = members;
        let members = &self.members;
        let handles = &self.handles;
        // A fetch whose task ended already has its outcome waiting, which settles it.
        let cancelled = self.queue.reclassify(
            |identity| is_member(ctx, members, identity),
            |ticket| handles.get(ticket).is_some_and(AbortHandle::is_finished),
        );
        self.abort(cancelled);
    }

    /// Starts the fetches that fell due, beside the event loop. A blob stored since its
    /// announcement needs no fetch.
    async fn start(&mut self, ctx: &HandlerCtx<'_>) {
        let now = Instant::now();
        let due = self.queue.start(now);
        if due.is_empty() {
            return;
        }
        let stored_hash = ctx
            .team_repo
            .get_blob_hash(ctx.team_id)
            .await
            .ok()
            .flatten();
        for fetch in due {
            if stored_hash.as_deref() == Some(fetch.offer.blob_hash.as_str()) {
                self.queue.finish(fetch.ticket, Outcome::Stored, now);
                continue;
            }
            let ticket = fetch.ticket;
            let handle = self.running.spawn(fetch_blob(
                ctx.endpoint.clone(),
                ctx.signer.clone(),
                Arc::clone(ctx.fetch_gate),
                ctx.team_id.to_string(),
                fetch,
            ));
            self.handles.insert(ticket, handle);
        }
    }

    /// Settles a fetch that ended: a fetched blob is reconciled under the team blob lock,
    /// and a failed fetch waits for its next attempt.
    async fn complete(
        &mut self,
        ctx: &HandlerCtx<'_>,
        joined: Result<(tokio::task::Id, Fetched), JoinError>,
    ) {
        let now = Instant::now();
        let (fetch, fetched) = match joined {
            Ok((_, ended)) => ended,
            Err(error) => {
                // An aborted fetch had its announcement replaced. A fetch that panicked
                // still frees its lane, as a failure.
                let id = error.id();
                let Some(ticket) = self
                    .handles
                    .iter()
                    .find(|(_, handle)| handle.id() == id)
                    .map(|(ticket, _)| *ticket)
                else {
                    return;
                };
                self.handles.remove(&ticket);
                if error.is_panic() {
                    let retry = may_retry(ctx, ticket.origin.kind).await;
                    self.queue.finish(ticket, Outcome::Failed { retry }, now);
                }
                return;
            }
        };
        self.handles.remove(&fetch.ticket);
        let blob = match fetched {
            Ok(blob) => blob,
            Err(e) => {
                log::debug!("[Sync] Blob fetch for team {} failed: {}", ctx.team_id, e);
                let retry = may_retry(ctx, fetch.ticket.origin.kind).await;
                self.queue
                    .finish(fetch.ticket, Outcome::Failed { retry }, now);
                return;
            }
        };
        let announcer = fetch.ticket.origin.identity;
        let received = ReceivedBlob {
            blob,
            version: fetch.offer.version,
            blob_hash: fetch.offer.blob_hash.clone(),
            announcer,
        };

        // Decide and apply under the per-team blob lock, so that a concurrent local
        // `mutate_as_admin` cannot interleave between our read and our write. A re-push
        // jitters, so it waits until the guard is released: we never sleep while holding
        // the lock.
        let reconciled = {
            let _guard = crate::domain::teams::blob_lock::lock(ctx.team_id).await;
            reconcile_locked(ctx, &received).await
        };
        // The applied blob may have changed who the members are.
        let stored_hash = ctx.team_repo.get_blob_hash(ctx.team_id).await;
        let stored = matches!(&stored_hash, Ok(Some(hash)) if *hash == fetch.offer.blob_hash);
        let members = match stored_hash {
            Ok(stored_hash) => self.read_members(ctx, stored_hash).await,
            Err(e) => Err(e),
        }
        .unwrap_or_else(|e| {
            log::warn!(
                "[Sync] Failed to read the members of team {}: {}",
                ctx.team_id,
                e
            );
            None
        });

        // The fetch counts as done only once its blob went through reconciliation.
        match reconciled {
            Ok(Reconciled {
                repush,
                authenticated,
                vouched,
                misversioned,
            }) => {
                // The envelope authenticates the blob, not its announcer: the announcement
                // becomes a floor only for an announcer that the stored copy or the blob
                // itself lists as a member.
                let listed = vouched
                    || is_member(ctx, members.as_ref().unwrap_or(&self.members), &announcer);
                // A blob stored already is settled. A blob announced under another version than
                // the one it signs turns away only its other versions. Any other blob gets a
                // floor only once it authenticated for a listed announcer, and without one the
                // lanes turn it away.
                let outcome = if stored && !authenticated {
                    Outcome::Stored
                } else if let Some(signed) = misversioned {
                    Outcome::Misversioned { signed }
                } else {
                    Outcome::Fetched {
                        floor: (authenticated && listed).then_some(Seen {
                            sequence: fetch.offer.sequence,
                            blob_hash: fetch.offer.blob_hash,
                        }),
                    }
                };
                self.queue.finish(fetch.ticket, outcome, now);
                if repush {
                    push_current_blob(ctx).await;
                }
            }
            // An infrastructure failure, such as a database that does not record an
            // eviction, passes: the blob is fetched again.
            Err(e @ TeamError::Infra(_)) => {
                log::warn!(
                    "[Sync] Failed to process blob for team {}: {}",
                    ctx.team_id,
                    e
                );
                let retry = may_retry(ctx, fetch.ticket.origin.kind).await;
                self.queue
                    .finish(fetch.ticket, Outcome::Failed { retry }, now);
            }
            // A blob that reconciliation cannot process fails the same way every time, so it
            // counts as fetched without a floor, and the lanes turn it away until the horizon
            // of its kind or until the stored copy changes, instead of fetching it again at
            // each announcement.
            Err(e) => {
                log::warn!("[Sync] Cannot process blob for team {}: {}", ctx.team_id, e);
                self.queue
                    .finish(fetch.ticket, Outcome::Fetched { floor: None }, now);
            }
        }
        if let Some(members) = members {
            self.adopt_members(ctx, members);
        }
    }
}

/// Whether the stored copy lists `identity`, which always holds for the member of this
/// device.
fn is_member(ctx: &HandlerCtx<'_>, members: &StoredMembers, identity: &Identity) -> bool {
    *identity == ctx.signer.verifying_key().to_bytes() || members.identities.contains(identity)
}

/// Whether a failed fetch of `kind` may be tried again. A soft-evicted device stops trying
/// the team blob fetches its former peers refuse, but still takes fresh announcements,
/// through which the survivors' branch recovers it (ADR 0007).
async fn may_retry(ctx: &HandlerCtx<'_>, kind: Kind) -> bool {
    kind == Kind::Tombstone || !ctx.team_repo.is_evicted(ctx.team_id).await.unwrap_or(false)
}

/// Where to fetch an announced blob from: the device that published it, then the neighbor
/// that relayed the announcement, which serves the blob once it has applied it. Never this
/// device.
fn sources(
    ctx: &HandlerCtx<'_>,
    provider: EndpointId,
    delivered_from: EndpointId,
) -> Vec<EndpointId> {
    let mut sources = vec![provider];
    if delivered_from != provider {
        sources.push(delivered_from);
    }
    sources.retain(|source| *source != ctx.endpoint.id());
    sources
}

/// Fetches an announced blob from its sources in turn, signing each request as the member
/// of this device. Each attempt holds a place for its sort of lane and the identity of its
/// announcer, so that a source that stalls takes up one place at most and an identity runs
/// one attempt at a time across teams, without keeping a place while it waits for its turn.
async fn fetch_blob(
    endpoint: Endpoint,
    signer: SigningKey,
    gate: Arc<FetchGate>,
    team_id: String,
    fetch: Fetch,
) -> Fetched {
    let mut failure = TeamError::Sync(format!(
        "No peer to fetch blob {} from",
        fetch.offer.blob_hash
    ));
    for source in fetch.offer.sources.clone() {
        let Some(_entry) = gate.enter(fetch.ticket.origin.identity, fetch.shared).await else {
            break;
        };
        let fetched = blob_transfer::fetch(
            &endpoint,
            &signer,
            source,
            &fetch.offer.blob_hash,
            fetch.offer.size,
        )
        .await;
        match fetched {
            Ok(blob) => return (fetch, Ok(blob)),
            Err(e) => {
                log::debug!("[Sync] Blob fetch for team {team_id} from {source} failed: {e}");
                failure = e;
            }
        }
    }
    (fetch, Err(failure))
}

/// Sleeps until `due`, or for an hour when nothing is due.
fn sleep_until(due: Option<Instant>) -> tokio::time::Sleep {
    let due = due.unwrap_or_else(|| Instant::now() + Duration::from_secs(60 * 60));
    tokio::time::sleep_until(tokio::time::Instant::from_std(due))
}

/// What reconciling a fetched blob did.
struct Reconciled {
    /// Whether to announce our current blob again, once the lock is released.
    repush: bool,
    /// Whether the fetched blob authenticated under the version its announcement names. A
    /// genuine blob announced under another version does not, and sets `misversioned`.
    authenticated: bool,
    /// Whether the fetched blob, once authenticated, lists its announcer as a member.
    vouched: bool,
    /// The version the fetched blob signs, when it authenticated but its announcement named
    /// another one.
    misversioned: Option<u64>,
}

/// Whether the authenticated control plane of `team` lists `identity` as a member.
fn vouches_for(team: &envelope::DecryptedTeam, identity: &Identity) -> bool {
    control::fold::resolve(&team.control_log)
        .state
        .members()
        .any(|member| {
            crypto::verifying_key_from_base64(&member.signing_identity)
                .is_ok_and(|key| key.to_bytes() == *identity)
        })
}

/// Reconciles a received frame against the **persisted** local blob while holding
/// the team blob lock. Returns whether the caller should re-broadcast our current
/// blob, outside the lock so as not to sleep under it, whether the frame
/// authenticated under its announced version, and whether it lists its announcer.
///
/// Conflict resolution is delegated to the CRDT: the decision comes from the two
/// Loro version vectors ([`crdt::compare`]), not the `u64` version, which orders neither
/// announcements nor CRDT merges. The sequence of their provider orders announcements,
/// the version a frame is announced under only has to match the version its blob signs,
/// and an unmergeable divergence reads it only to break a tie between rotation
/// generations. This removes the old blind "higher version wins" overwrite that could
/// erase a peer's concurrent edit.
async fn reconcile_locked(
    ctx: &HandlerCtx<'_>,
    msg: &ReceivedBlob,
) -> crate::domain::teams::error::Result<Reconciled> {
    // The pinned genesis anchor is mandatory: with no anchor we cannot authenticate
    // anything, so the only safe action is to ignore the frame (fail-closed).
    let Some(trusted_genesis) = ctx.team_repo.get_trusted_genesis_hash(ctx.team_id).await? else {
        log::warn!(
            "[Sync] Team {} has no genesis anchor; ignoring frame",
            ctx.team_id
        );
        return Ok(Reconciled {
            repush: false,
            authenticated: false,
            vouched: false,
            misversioned: None,
        });
    };
    let local_blob = ctx.team_repo.get_blob(ctx.team_id).await?;
    let local_hash = local_blob
        .as_deref()
        .map(|b| crypto::sha256_hex(b.as_bytes()));

    // Fast path: byte-identical blob already stored → nothing to do, no decrypt.
    if local_hash.as_deref() == Some(msg.blob_hash.as_str()) {
        log::debug!(
            "[Sync] Same blob already stored for team {}, ignoring",
            ctx.team_id
        );
        return Ok(Reconciled {
            repush: false,
            authenticated: false,
            vouched: false,
            misversioned: None,
        });
    }

    // Decrypt and authenticate the remote blob.
    //
    // SECURITY: `msg.blob` and `msg.version` live OUTSIDE the signed envelope, and any
    // identity can sign an announcement, so they are fully attacker-controlled. Any
    // destructive action (eviction) must be derived
    // only from a blob that decrypts AND whose genesis anchor + Ed25519 signature
    // verify (`decrypt_team_blob` enforces all three). A frame we cannot authenticate
    // is always ignored, never actioned, so a remote peer cannot trigger local deletion.
    let decrypt_result = envelope::decrypt_team_blob(&msg.blob, ctx.secret_key, &trusted_genesis);

    let decrypted_remote = match classify_remote_frame(msg.version, decrypt_result) {
        RemoteFrame::Ignore => {
            log::debug!(
                "[Sync] Ignoring unauthenticated or inconsistent frame for team {}",
                ctx.team_id
            );
            return Ok(Reconciled {
                repush: false,
                authenticated: false,
                vouched: false,
                misversioned: None,
            });
        }
        RemoteFrame::Misversioned(signed) => {
            log::debug!(
                "[Sync] Ignoring a frame for team {} announced under another version than its v{signed}",
                ctx.team_id
            );
            return Ok(Reconciled {
                repush: false,
                authenticated: false,
                vouched: false,
                misversioned: Some(signed),
            });
        }
        RemoteFrame::SelfAbsent(remote) => {
            // §9 anti-replay: the frame's fold drops us, but a replayed stale removal
            // must not re-evict a member who has since been re-added. Re-fold the union
            // of our local log and the frame's; evict only if we are still absent there
            // (or we hold no local team to merge against).
            let genuinely_evicted = match &local_blob {
                Some(local_blob) => {
                    let local =
                        envelope::decrypt_team_blob(local_blob, ctx.secret_key, &trusted_genesis)?;
                    let self_pk = crypto::public_key_from_secret(ctx.secret_key)?;
                    evicted_after_union(&local.control_log, &remote.control_log, &self_pk)
                }
                None => false,
            };
            if genuinely_evicted {
                handle_eviction(ctx).await?;
            } else {
                log::debug!(
                    "[Sync] Ignoring a removal frame for team {} (we are still a member \
                     in the unioned control log — replayed/stale)",
                    ctx.team_id
                );
            }
            return Ok(Reconciled {
                repush: false,
                authenticated: true,
                vouched: vouches_for(&remote, &msg.announcer),
                misversioned: None,
            });
        }
        RemoteFrame::Accept(decrypted) => *decrypted,
    };
    let authenticated = true;
    let vouched = vouches_for(&decrypted_remote, &msg.announcer);

    // No local blob yet → adopt the authenticated remote as our baseline.
    let Some(local_blob) = local_blob else {
        adopt_remote(ctx, &msg.blob, &decrypted_remote).await?;
        return Ok(Reconciled {
            repush: false,
            authenticated,
            vouched,
            misversioned: None,
        });
    };
    let decrypted_local =
        envelope::decrypt_team_blob(&local_blob, ctx.secret_key, &trusted_genesis)?;

    // The decision (fork-authority gate composed with the CRDT causality) is a pure
    // function so the COMPOSITION — the gate runs BEFORE `crdt::compare` — is testable;
    // here we only execute the chosen action's I/O.
    let action = decide_reconcile(ctx.team_id, &decrypted_local, &decrypted_remote)?;
    if matches!(
        action,
        ReconcileAction::AdoptRemote
            | ReconcileAction::ConvergeOntoRemote
            | ReconcileAction::AdminMerge
    ) {
        emit_control_audit(ctx.team_id, &decrypted_local, &decrypted_remote);
    }
    let repush = match action {
        ReconcileAction::KeepQuiet => false,
        ReconcileAction::KeepAndRepush => true,
        ReconcileAction::AdoptRemote => {
            adopt_remote(ctx, &msg.blob, &decrypted_remote).await?;
            false
        }
        ReconcileAction::ConvergeOntoRemote => {
            converge_onto_remote(ctx, &msg.blob, &decrypted_local, &decrypted_remote).await?
        }
        ReconcileAction::AdminMerge => {
            // Only an admin holds the signing key, so only an admin may sign the merge
            // and rebroadcast it — the convergence driver. Returns whether to re-push
            // (true only when we win an unmergeable gap).
            apply_admin_merge(ctx, &msg.blob, &decrypted_local, &decrypted_remote).await?
        }
    };
    Ok(Reconciled {
        repush,
        authenticated,
        vouched,
        misversioned: None,
    })
}

/// What [`reconcile_locked`] should do with an authenticated remote frame, once the
/// pure decision has been made — separated from the I/O so the decision logic is
/// unit-testable end to end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReconcileAction {
    /// Keep our blob; nothing to converge (`Ok(false)`).
    KeepQuiet,
    /// Keep our blob and re-push it so a stale peer converges (`Ok(true)`).
    KeepAndRepush,
    /// Adopt the authenticated remote blob verbatim.
    AdoptRemote,
    /// Converge onto the remote's authority branch (§7 recovery, or the log-preserving
    /// union when the remote data plane dominates but does not cover our control ops).
    ConvergeOntoRemote,
    /// Genuine divergence and we are admin: sign the convergent merge and rebroadcast.
    AdminMerge,
}

/// The pure reconcile decision between two AUTHENTICATED decrypted views (no I/O).
///
/// SECURITY: the control-plane fork-authority gate (§5.3/§7 — defect #4's C1/C3) is
/// decided BEFORE the data-plane `crdt::compare`, on the fold of the UNION of the two
/// control logs. A forged or stale branch can carry an arbitrarily newer version
/// vector, so a frame whose authority lost the fork must never reach the CRDT
/// comparison. Extracting this composition (not just the individual predicates) is
/// what lets a test pin the ordering: reorder the two and an eclipsed victim never
/// recovers.
fn decide_reconcile(
    team_id: &str,
    local: &envelope::DecryptedTeam,
    remote: &envelope::DecryptedTeam,
) -> crate::domain::teams::error::Result<ReconcileAction> {
    match fork_authority(local, remote) {
        ForkAuthority::RemoteStale => {
            log::warn!(
                "[Sync] Frame for team {team_id} signs with a data key the unioned control \
                 plane supersedes; ignoring and re-pushing ours so the stale peer recovers"
            );
            return Ok(ReconcileAction::KeepAndRepush);
        }
        ForkAuthority::Unresolved => {
            log::warn!(
                "[Sync] Neither side of team {team_id} signs with the unioned control plane's \
                 data key; ignoring the frame (fail closed)"
            );
            return Ok(ReconcileAction::KeepQuiet);
        }
        ForkAuthority::LocalSuperseded => {
            // §7 recovery: our branch lost the fork — an eclipsed peer receiving the
            // survivor's branch, or a peer that missed a rotation.
            return Ok(ReconcileAction::ConvergeOntoRemote);
        }
        ForkAuthority::Aligned => {}
    }

    // The CRDT version vectors decide — the u64 version no longer gates merges.
    Ok(match crdt::compare(&local.snapshot, &remote.snapshot)? {
        // Identical histories: keep ours, nothing to converge.
        Causality::Equal => ReconcileAction::KeepQuiet,
        // We already hold every remote op: keep ours, nudge the stale peer.
        Causality::RemoteContained => ReconcileAction::KeepAndRepush,
        // Remote dominates the data plane. When its log also carries every local
        // control op, adopt it verbatim; otherwise converge without dropping ours
        // (union + re-sign when we hold the key — the P2.1a adopt-verbatim gap).
        Causality::RemoteNewer => {
            if remote_log_covers(local, remote) {
                ReconcileAction::AdoptRemote
            } else {
                ReconcileAction::ConvergeOntoRemote
            }
        }
        // Genuine divergence: an admin signs the merge; a non-admin cannot produce
        // signed state, so it adopts the authenticated remote for the read view and
        // waits for an admin's signed merge to arrive (as RemoteNewer).
        Causality::Concurrent => {
            if local.is_admin {
                ReconcileAction::AdminMerge
            } else {
                ReconcileAction::AdoptRemote
            }
        }
    })
}

/// Security verdict for a received frame, decided after attempting to decrypt and
/// fully authenticate it (genesis anchor + signature, inside `decrypt_team_blob`).
enum RemoteFrame {
    /// Unauthenticated or self-inconsistent: drop without any side effect.
    Ignore,
    /// Authenticated, but announced under another version than the one it signs, which it
    /// carries: drop, since only an announcement under that version may be reconciled.
    Misversioned(u64),
    /// Authenticated, but the frame's own fold no longer lists us. Carries the
    /// decrypted blob so the caller can run the §9 anti-replay guard (re-fold against
    /// our local log) before actually evicting.
    SelfAbsent(Box<envelope::DecryptedTeam>),
    /// Authenticated and version-consistent — proceed with apply/merge.
    Accept(Box<envelope::DecryptedTeam>),
}

/// Classifies a received frame from its decryption outcome.
///
/// `decrypt_team_blob` has already enforced the genesis anchor and the payload
/// signature, so an `Err` is unauthenticated (forged, re-rooted, or simply not
/// addressed to us) and is ignored — a remote peer can never trigger local deletion
/// with an unauthenticated message. `SelfAbsent` is returned when the authenticated
/// blob's control-plane fold no longer lists our age public key; whether that is a
/// genuine eviction or a replayed stale removal is decided by the caller against our
/// local log (the eviction is destructive, so it must not act on one frame alone).
fn classify_remote_frame(
    wire_version: u64,
    decrypt_result: crate::domain::teams::error::Result<envelope::DecryptedTeam>,
) -> RemoteFrame {
    let Ok(decrypted) = decrypt_result else {
        return RemoteFrame::Ignore;
    };

    // The signed version is authoritative, and every announcement carries the version
    // its blob signs. A frame announced under another version was misannounced, so it is
    // not reconciled under a claim its blob contradicts, and the version it signs tells
    // which announcements of it still may be.
    if decrypted.version != wire_version {
        return RemoteFrame::Misversioned(decrypted.version);
    }

    if !decrypted.is_member {
        return RemoteFrame::SelfAbsent(Box::new(decrypted));
    }

    RemoteFrame::Accept(Box::new(decrypted))
}

/// The control-plane authority verdict between our persisted local blob and an
/// authenticated remote frame, decided by folding the UNION of the two control logs
/// (§5.3 remove-wins fork resolution). Comparing each side's signing data key
/// against the union's establishes which branch — if any — lost the fork: a removed
/// admin's forged branch folds to a superseded key once the survivor's removal is in
/// view, however new its version vector claims to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ForkAuthority {
    /// Both sides sign with the data key the union folds to — same authority branch;
    /// the data-plane CRDT decides.
    Aligned,
    /// The remote's data key lost the fork (a stale peer, or a removed admin's
    /// forgery): never adopt; re-push ours so the stale peer recovers.
    RemoteStale,
    /// OUR data key lost the fork while the remote's holds it — we are the eclipsed
    /// or stale side: converge onto the remote branch (§7 recovery).
    LocalSuperseded,
    /// Neither side signs with the union's data key (or the union folds to none):
    /// fail closed, keep ours, wait for a peer holding the authoritative branch.
    Unresolved,
}

/// Classifies the fork between two authenticated views (see [`ForkAuthority`]).
fn fork_authority(
    local: &envelope::DecryptedTeam,
    remote: &envelope::DecryptedTeam,
) -> ForkAuthority {
    let union = control::fold::union(&local.control_log, &remote.control_log);
    let resolution = control::fold::resolve(&union);
    let Some(union_key) = resolution.state.data_key() else {
        return ForkAuthority::Unresolved;
    };
    match (
        local.team_verifying_key == union_key,
        remote.team_verifying_key == union_key,
    ) {
        (true, true) => ForkAuthority::Aligned,
        (true, false) => ForkAuthority::RemoteStale,
        (false, true) => ForkAuthority::LocalSuperseded,
        (false, false) => ForkAuthority::Unresolved,
    }
}

/// Emits the control-plane attribution trail (§C4, phase P3) for a remote frame that
/// changes our authority: an info line per applied op with the identity that authored
/// it and the resolved membership summary, plus a WARN line per op the union fold
/// rejected — a forged or superseded op that lost the §5.3 fork, the security-relevant
/// half of the trail. Runs only on the state-changing reconcile actions, so it does not
/// narrate every gossip heartbeat.
fn emit_control_audit(
    team_id: &str,
    local: &envelope::DecryptedTeam,
    remote: &envelope::DecryptedTeam,
) {
    let union = control::fold::union(&local.control_log, &remote.control_log);
    let resolution = control::fold::resolve(&union);
    for record in control::audit::audit_records(&resolution, &union) {
        match record {
            AuditRecord::Rejected { op, author, reason } => log::warn!(
                "[Audit] Team {team_id}: rejected control op {} by {author} ({reason:?})",
                op.to_hex()
            ),
            AuditRecord::Applied { op, author } => log::info!(
                "[Audit] Team {team_id}: applied control op {} by {author}",
                op.to_hex()
            ),
            AuditRecord::Pending { op, author } => log::debug!(
                "[Audit] Team {team_id}: pending control op {} by {author}",
                op.to_hex()
            ),
            AuditRecord::Resolved { members, admins } => log::info!(
                "[Audit] Team {team_id}: authority resolves to {members} member(s), {admins} admin(s)"
            ),
        }
    }
}

/// Whether the remote log already carries every local control op (by id) — the case
/// where a verbatim adoption drops nothing from the control plane.
fn remote_log_covers(local: &envelope::DecryptedTeam, remote: &envelope::DecryptedTeam) -> bool {
    let remote_ids: std::collections::BTreeSet<_> = remote
        .control_log
        .iter()
        .map(control::op::ControlOp::id)
        .collect();
    local
        .control_log
        .iter()
        .all(|op| remote_ids.contains(&op.id()))
}

/// Aligns the data-plane member list with the folded control plane — the authority.
/// Under a conflicting fork the CRDT union can resurrect an entry the fold rejects
/// (a member admitted by a struck op, or one whose removal only the other branch
/// carries); since this list selects the age RECIPIENTS of the blob, it must never
/// outgrow the fold. Filter-only, with roles and pinned identities re-aligned; a
/// fold member with no data entry is left for the peer holding its descriptive
/// fields to re-supply (the next merge unions it back in).
fn align_members_with_fold(members: &mut Vec<TeamMember>, authority: &control::fold::ControlState) {
    members.retain_mut(|m| match authority.member(&m.public_key) {
        Some(resolved) => {
            m.role = resolved.role;
            m.signing_identity = resolved.signing_identity.clone();
            true
        }
        None => false,
    });
}

/// §9 anti-replay eviction guard (pure). The remote frame's fold no longer lists
/// `self_pk`; decide whether that is a GENUINE eviction by re-folding the UNION of our
/// local and the remote control logs. A replayed stale `RemoveMember` is out-voted by a
/// causally-later `AddMember` in the local log (so a re-added member is not re-evicted),
/// while a genuine removal we have not yet applied still resolves to absent. With no
/// local log there is nothing to merge — the frame stands on its own.
fn evicted_after_union(
    local_log: &[control::op::ControlOp],
    remote_log: &[control::op::ControlOp],
    self_pk: &str,
) -> bool {
    let union = control::fold::union(local_log, remote_log);
    control::fold::resolve(&union)
        .state
        .member(self_pk)
        .is_none()
}

/// Persists a blob as the team's new local state, records the version it signs, and
/// emits a UI event.
async fn persist_and_emit(
    ctx: &HandlerCtx<'_>,
    blob: &str,
    version: u64,
) -> crate::domain::teams::error::Result<()> {
    ctx.team_repo.apply_remote_blob(ctx.team_id, blob).await?;
    // Recovery choke point: reaching here means we hold an authenticated blob in which
    // we are a member (only member frames get persisted). If we were soft-evicted by an
    // eclipse-forged tombstone, the survivor's branch has now reinstated us — clear the
    // marker so the team leaves the evicted state.
    if let Err(e) = ctx.team_repo.clear_evicted(ctx.team_id).await {
        log::warn!(
            "[Sync] Failed to clear eviction marker for team {}: {}",
            ctx.team_id,
            e
        );
    }
    ctx.blob_versions
        .write()
        .await
        .entry(ctx.team_id.to_string())
        .or_default()
        .record(crypto::sha256_hex(blob.as_bytes()), version);
    log::info!("[Sync] Applied blob v{} for team {}", version, ctx.team_id);
    ctx.emitter.emit_serialized(
        events::TEAM_BLOB_UPDATED,
        &typed_events::TeamBlobUpdated {
            team_id: ctx.team_id.to_string(),
        },
    );
    Ok(())
}

/// Adopts an authenticated remote blob verbatim as our new local state.
async fn adopt_remote(
    ctx: &HandlerCtx<'_>,
    blob: &str,
    decrypted: &envelope::DecryptedTeam,
) -> crate::domain::teams::error::Result<()> {
    persist_and_emit(ctx, blob, decrypted.version).await
}

/// Converges onto the remote's authority branch (§7 recovery, and the log-preserving
/// replacement of a plain adoption). When we hold the signing key for the data key
/// the UNIONED control log folds to, we merge: the signed result carries the union
/// of both logs and our concurrent data edits, and re-broadcasts — healing the whole
/// topic. Otherwise we adopt the authenticated remote verbatim: its log carries the
/// authoritative branch (including any removal that invalidated ours), so from then
/// on [`fork_authority`] rejects every replay or extension of the losing branch —
/// the property that makes an eclipse capture transient (#4 C1).
async fn converge_onto_remote(
    ctx: &HandlerCtx<'_>,
    remote_blob: &str,
    local: &envelope::DecryptedTeam,
    remote: &envelope::DecryptedTeam,
) -> crate::domain::teams::error::Result<bool> {
    let union = control::fold::union(&local.control_log, &remote.control_log);
    let can_sign_union = control::fold::resolve(&union)
        .state
        .data_key()
        .is_some_and(|key| merge_signing_material(key, local, remote).is_ok());
    if can_sign_union {
        apply_admin_merge(ctx, remote_blob, local, remote).await
    } else {
        adopt_remote(ctx, remote_blob, remote).await?;
        Ok(false)
    }
}

/// The signing key a re-signed merge must use: the secret for the data key the unioned
/// control log folds to (`merged_data_key`), held by whichever side established it.
///
/// Because the merged blob carries that same unioned log, signing with this key makes
/// the blob self-consistent BY CONSTRUCTION — every peer folds the same log to the same
/// data key and verifies the signature against it (this is what lets concurrent dual
/// rotations converge instead of bricking, and removes the P2.3a parity-disagreement
/// hazard). Errors if we hold neither side's matching key (we then drop the frame rather
/// than sign an unverifiable blob); the merge is re-driven once we receive the key.
fn merge_signing_material<'a>(
    merged_data_key: &str,
    local: &'a envelope::DecryptedTeam,
    remote: &'a envelope::DecryptedTeam,
) -> crate::domain::teams::error::Result<&'a str> {
    for side in [local, remote] {
        if side.team_verifying_key == merged_data_key
            && let Some(sk) = side.team_signing_key.as_deref()
        {
            return Ok(sk);
        }
    }
    Err(TeamError::NotAdmin(
        "no held signing key matches the merged data key".into(),
    ))
}

/// Builds the signed, merged team blob from two divergent decrypted views — the
/// pure (no-I/O) core of [`apply_admin_merge`], so the merge logic is unit-testable.
///
/// Steps: CRDT union of the two snapshots → open-window rotation reconciliation → fold
/// the reconciled payload back into the snapshot → union the control logs → sign with
/// the data key that union folds to. The reconcile runs here on purpose: a concurrent
/// merge is exactly where a credential created concurrently with a removal reappears (a
/// member removed on one device, a server/integration added on another), and the
/// merging admin is the one positioned to rotate it — see
/// [`TeamService::regenerate_exposed_unprovisioned_servers`]. Signing with the unioned
/// log's folded data key makes the merged blob decrypt for every peer (including under
/// a concurrent dual rotation); `None` when a shallow-history gap makes a lossless merge
/// impossible. Returns `(blob, version)`.
fn build_merged_blob(
    local: &envelope::DecryptedTeam,
    remote: &envelope::DecryptedTeam,
) -> crate::domain::teams::error::Result<Option<(String, u64)>> {
    // A compacted (shallow) local doc cannot absorb a remote that branched below
    // its dropped history: Loro would park those ops as pending and we'd sign a
    // blob silently missing the remote's edits. `merge` reports that as
    // `Incomplete`; signal the caller to converge by adopting a deterministic
    // winner (re-onboard) rather than producing a lossy merge.
    let Some(base) = crdt::merge(&local.snapshot, &remote.snapshot)?.snapshot() else {
        return Ok(None);
    };
    let mut merged_payload = crdt::hydrate(&base)?;

    let authority = seal_union_authority(local, remote)?;
    // The CRDT union can resurrect a member the folded authority rejects (an entry
    // added on a losing fork); the member list drives the age recipients, so it is
    // clamped to the fold before the blob is sealed.
    align_members_with_fold(&mut merged_payload.members, &authority.state);

    Ok(Some(seal_blob(
        &mut merged_payload,
        &base,
        &authority,
        local,
        remote,
    )?))
}

/// The folded authority of the UNION of two divergent control logs — the single
/// source every seal path (admin merge, remove-wins) derives its data key, recipient
/// clamp, and re-signing key from. The `union → resolve → data_key` pipeline used to
/// be copied verbatim into both seal functions; computing it ONCE and threading it
/// removes the drift hazard that class of duplication carries (the purge-anchor bug
/// lived in exactly such a copy). Errors when the merged log folds to no data key.
struct UnionAuthority {
    control_log: Vec<control::op::ControlOp>,
    state: control::fold::ControlState,
    data_key: String,
}

fn seal_union_authority(
    local: &envelope::DecryptedTeam,
    remote: &envelope::DecryptedTeam,
) -> crate::domain::teams::error::Result<UnionAuthority> {
    let control_log = control::fold::union(&local.control_log, &remote.control_log);
    let state = control::fold::resolve(&control_log).state;
    let data_key = state
        .data_key()
        .ok_or_else(|| TeamError::SignatureInvalid("merged control log has no data key".into()))?
        .to_string();
    Ok(UnionAuthority {
        control_log,
        state,
        data_key,
    })
}

/// Seals a reconciled payload into a signed team blob against a shared
/// [`UnionAuthority`]: regenerates exposed unprovisioned-server credentials, folds the
/// payload back onto `base_snapshot`, and signs with the data key the unioned control
/// log folds to (held by whichever side established it — [`merge_signing_material`]).
///
/// The recipient list must ALREADY be clamped to `authority.state` by the caller: the
/// two seal paths clamp at different points (the admin merge once up front; remove-wins
/// interleaves the clamp with its drop-count accounting), so the shared tail takes an
/// already-authoritative member list. Signing with the folded key makes the blob
/// self-consistent for every peer. Returns `(blob, version = max(local, remote) + 1)`.
fn seal_blob(
    payload: &mut envelope::TeamPayload,
    base_snapshot: &[u8],
    authority: &UnionAuthority,
    local: &envelope::DecryptedTeam,
    remote: &envelope::DecryptedTeam,
) -> crate::domain::teams::error::Result<(String, u64)> {
    TeamService::regenerate_exposed_unprovisioned_servers(payload)?;
    let snapshot = crdt::apply_onto(base_snapshot, payload)?;
    let version = local.version.max(remote.version) + 1;

    let signing_key_b64 = merge_signing_material(&authority.data_key, local, remote)?;
    let signing_key = crypto::signing_key_from_base64(signing_key_b64)?;

    let blob = envelope::create_team_blob(
        &payload.members,
        &snapshot,
        &envelope::BlobAuthority {
            signing_key: &signing_key,
            control_log: &authority.control_log,
            version,
        },
    )?;
    Ok((blob, version))
}

/// Picks the deterministic BYTE winner between two divergent blobs that CANNOT be
/// merged (a shallow-history gap left them un-reconcilable). Both peers run this on
/// the same pair and necessarily agree, so only the winner's bytes survive: the
/// loser at most re-signs a descendant of them, and the pair converges without
/// oscillation. It decides *whose bytes survive*, NOT whether a removal or a
/// site-secret record is preserved; that is the job of [`build_winner_blob`], run
/// by the winner before it re-signs, and of [`build_loser_blob`].
///
/// Order: higher **rotation generation** first (more removals — keep the larger
/// revocation state), then the higher signed **version**, then a content **hash**
/// as a final symmetric tiebreak. Returns whether the REMOTE should win.
fn unmergeable_winner_is_remote(
    local: &envelope::DecryptedTeam,
    remote: &envelope::DecryptedTeam,
) -> bool {
    let key = |d: &envelope::DecryptedTeam| {
        (
            d.payload.rotation_generation,
            d.version,
            crypto::sha256_hex(&d.snapshot),
        )
    };
    key(remote) > key(local)
}

/// Admin-side convergence for a genuine divergence: import the remote snapshot
/// into ours (idempotent, commutative), re-sign the merged snapshot, persist it,
/// and rebroadcast so every peer converges.
///
/// Only an admin reaches this path (holds the signing key). The broadcast is a
/// non-blocking send with no jitter, so it does not sleep while the blob lock is
/// held. The merged version is `max(local, remote) + 1`, so that the `u64` grows past
/// both sides, although the CRDT's own causality decides merges.
///
/// The merge is signed with the data key the unioned control log folds to (see
/// [`merge_signing_material`]): re-signing with a stale key would silently revert a
/// concurrent rotation — and a rotation on member removal is what revokes a removed
/// admin, so reverting it would let them regain trust.
async fn apply_admin_merge(
    ctx: &HandlerCtx<'_>,
    remote_blob: &str,
    decrypted_local: &envelope::DecryptedTeam,
    decrypted_remote: &envelope::DecryptedTeam,
) -> crate::domain::teams::error::Result<bool> {
    let Some((merged_blob, merge_version)) = build_merged_blob(decrypted_local, decrypted_remote)?
    else {
        // Compaction dropped the history needed to merge the remote losslessly:
        // converge on a deterministic winner instead of signing a lossy merge.
        return reconcile_unmergeable(ctx, remote_blob, decrypted_local, decrypted_remote).await;
    };

    persist_and_broadcast(ctx, merged_blob, merge_version).await?;
    log::info!(
        "[Sync] Merged to v{} for team {}",
        merge_version,
        ctx.team_id
    );
    Ok(false)
}

/// Persists a signed blob as our new local state and announces it to the topic so
/// peers converge. A non-blocking send with no jitter — safe under the blob lock, and
/// peers fetch the blob outside theirs. Announcement failures are logged, not
/// propagated: the persist already succeeded, and a peer's re-push (or ours on the
/// next event) retries delivery.
async fn persist_and_broadcast(
    ctx: &HandlerCtx<'_>,
    blob: String,
    version: u64,
) -> crate::domain::teams::error::Result<()> {
    persist_and_emit(ctx, &blob, version).await?;
    if let Err(e) = ctx.announcer().publish(&blob, version).await {
        log::warn!(
            "[Sync] Failed to announce blob for team {}: {e}",
            ctx.team_id
        );
    }
    Ok(())
}

/// Converges two blobs that a shallow-history gap made un-mergeable.
///
/// A verbatim adopt of one side would silently DROP the other's ops, and if those
/// include a member removal, that re-admits a removed member: the removal's CRDT
/// delete op lives below the shallow root and cannot merge, so it is invisible to
/// the lossless path. So neither side adopts the deterministic byte winner blindly.
/// Both clamp the winner's member list to the unioned control plane, which drops any
/// member either branch removed and re-aligns roles and pinned identities. The winning
/// admin also drops any member the loser no longer lists ([`build_winner_blob`]), then
/// re-signs and rebroadcasts. A loser whose clamp changes the winner's member list
/// re-signs that list onto the winner's snapshot ([`build_loser_blob`]) instead of
/// adopting the winner verbatim, so a removal on either side is preserved even when
/// the winner never fetches the loser's own blob.
///
/// Site-secret emissions and incidents are additive, immutable records (ADR 0023),
/// so they cross the gap in both directions. The winner carries the loser's into its
/// re-signed blob, and a loser holding records the winner lacks re-signs them onto
/// the winner's snapshot as well. A re-signed blob starts from the higher generation
/// of both sides and advances it by each member its clamp drops. The loser's blob
/// descends from the winner, so it merges losslessly with the winner and with the
/// winner's own reconciliation. A no-op reconcile re-pushes without bumping, so it
/// terminates. A loser that cannot sign the union fails here and keeps its blob,
/// which the winner reconciles once it fetches it.
///
/// Residual: a removal on a branch the winner has not itself observed cannot be
/// applied here, since we only hold the two blobs in front of us; it is recovered once
/// that branch reaches the winner. The complete fix is explicit removal tombstones
/// carried in snapshot state, a separate follow-up. A removal written on a branch
/// whose data key the union supersedes is lost when its device cannot sign the union:
/// [`converge_onto_remote`] then adopts the rotated branch verbatim, and the peers of
/// that branch reject the superseded blob as stale. Other non-membership concurrent
/// edits on the losing side are still dropped, the documented re-onboard cost of
/// out-running the retention window.
async fn reconcile_unmergeable(
    ctx: &HandlerCtx<'_>,
    remote_blob: &str,
    decrypted_local: &envelope::DecryptedTeam,
    decrypted_remote: &envelope::DecryptedTeam,
) -> crate::domain::teams::error::Result<bool> {
    if unmergeable_winner_is_remote(decrypted_local, decrypted_remote) {
        if let Some((blob, version)) = build_loser_blob(decrypted_local, decrypted_remote)? {
            // We lose the byte tiebreak but hold removals, roles or site-secret records
            // the winner lacks: re-sign them onto its snapshot instead of dropping them
            // with our bytes.
            log::warn!(
                "[Sync] Unmergeable shallow gap for team {}; carried members and site-secret records onto the remote winner, re-signed v{}",
                ctx.team_id,
                version
            );
            persist_and_broadcast(ctx, blob, version).await?;
        } else {
            // Remote wins the byte tiebreak and already reflects every removal, role and
            // site-secret record we hold: adopt it verbatim.
            log::warn!(
                "[Sync] Unmergeable shallow gap for team {}; re-onboarding onto remote winner",
                ctx.team_id
            );
            adopt_remote(ctx, remote_blob, decrypted_remote).await?;
        }
        Ok(false)
    } else if let Some((blob, version)) = build_winner_blob(decrypted_local, decrypted_remote)? {
        // We win and the remote reveals member removals we had not applied, roles or
        // identities the unioned control plane sets, or site-secret records we lack:
        // preserve them, advance the generation for any removal, re-sign and
        // rebroadcast so that neither a revocation nor an incident is silently undone.
        log::warn!(
            "[Sync] Unmergeable shallow gap for team {}; aligned members and carried site-secret records, re-signed v{}",
            ctx.team_id,
            version
        );
        persist_and_broadcast(ctx, blob, version).await?;
        Ok(false)
    } else {
        // We win and already reflect every member and site-secret record the remote
        // knows: keep ours and re-push so the lagged peer adopts it.
        log::warn!(
            "[Sync] Unmergeable shallow gap for team {}; keeping local winner and re-pushing",
            ctx.team_id
        );
        Ok(true)
    }
}

/// Builds the winning side's blob with **remove-wins** membership applied against
/// the loser: drops any member the `remote` no longer lists, a removal that branched
/// below our shallow root so that its delete op could not merge, AND any member the
/// folded control plane rejects but the data plane still lists, a recipient the
/// authority never granted. The clamp also re-aligns roles and pinned identities with
/// the folded control plane. The rotation generation starts from ours, which winner
/// selection already makes the higher one, and advances by the total number dropped, so
/// that credentials those members held are re-flagged exposed, matching the count a
/// lossless merge would accumulate. When the loser also re-seals from our original blob,
/// both advances merge, and the generation may exceed the removals by the members only
/// the loser's branch removed, which errs toward rotating credentials. It also
/// carries in the site-secret emissions and incidents only the loser holds, which are
/// additive and immutable (ADR 0023). Returns `None` only when the clamped member list
/// equals ours entry for entry and the loser holds no such record: nothing to
/// reconcile, so the caller keeps and re-pushes its blob.
///
/// The fold clamp runs before the `None` check: a divergence whose only difference is
/// a fold-rejected member, or a role or identity the fold sets, must still produce a
/// clamped blob rather than re-pushing a local winner that still encrypts for that
/// member or grants it the role its own list says.
///
/// Erring toward removal is deliberate: a member absent from the remote could also
/// be one WE added concurrently. Re-adding such a member is cheap, whereas
/// re-admitting a removed one is a revocation breach.
fn build_winner_blob(
    local: &envelope::DecryptedTeam,
    remote: &envelope::DecryptedTeam,
) -> crate::domain::teams::error::Result<Option<(String, u64)>> {
    use std::collections::HashSet;
    let remote_members: HashSet<&str> = remote
        .payload
        .members
        .iter()
        .map(|m| m.public_key.as_str())
        .collect();

    let mut payload = local.payload.clone();
    let before = payload.members.len();
    payload
        .members
        .retain(|m| remote_members.contains(m.public_key.as_str()));
    let retain_dropped = before - payload.members.len();

    let authority = seal_union_authority(local, remote)?;

    // The recipient clamp, the same as in [`build_merged_blob`], can drop further
    // members the fold rejects but both data planes still list, and re-align roles and
    // pinned identities. The drops are counted so that the generation bump reflects
    // EVERY member whose access is revoked here, and the clamped list is compared so
    // that a divergence differing ONLY by a fold-rejected member, a role or an identity
    // is not mistaken for nothing to do.
    let after_retain = payload.members.len();
    align_members_with_fold(&mut payload.members, &authority.state);
    let align_dropped = after_retain - payload.members.len();

    let dropped = (retain_dropped + align_dropped) as u64;
    let carried = crate::domain::servers::deployment::secrets::carry_immutable_records(
        &mut payload,
        &remote.payload,
    );
    if !carried && payload.members == local.payload.members {
        return Ok(None);
    }
    payload.rotation_generation = local.payload.rotation_generation + dropped;

    Ok(Some(seal_blob(
        &mut payload,
        &local.snapshot,
        &authority,
        local,
        remote,
    )?))
}

/// Builds the LOSING side's blob when it holds site-secret emissions, incidents or retired
/// integrations the byte winner lacks, or when clamping the winner's member list to the unioned
/// authority changes it: a member only our branch removed, or a role or pinned
/// identity only our branch set. Adopting the winner verbatim would drop them. An
/// incident dropped here lets a compromised site publish again, and a removal dropped
/// here survives only if the winner fetches our former blob, which a later
/// announcement of ours can keep it from doing. Instead the winner's payload receives
/// them and is sealed onto the WINNER's snapshot, so the result descends from the
/// winner and merges losslessly with it and with its own reconciliation. The
/// generation starts from the winner's, which winner selection already makes the higher
/// one, and advances by each member the clamp drops, as in [`build_winner_blob`]:
/// otherwise a winner adopting this descendant would count two removals as one. When
/// the winner also reconciles our original blob, both advances merge, and the
/// generation may exceed the removals by the members only our branch removed, which
/// errs toward rotating credentials. Returns `None` when the winner
/// already reflects all of them, and the caller adopts it.
fn build_loser_blob(
    local: &envelope::DecryptedTeam,
    remote: &envelope::DecryptedTeam,
) -> crate::domain::teams::error::Result<Option<(String, u64)>> {
    let mut payload = remote.payload.clone();
    let carried = crate::domain::servers::deployment::secrets::carry_immutable_records(
        &mut payload,
        &local.payload,
    );
    let authority = seal_union_authority(local, remote)?;
    align_members_with_fold(&mut payload.members, &authority.state);
    if !carried && payload.members == remote.payload.members {
        return Ok(None);
    }
    let dropped = (remote.payload.members.len() - payload.members.len()) as u64;
    payload.rotation_generation = remote.payload.rotation_generation + dropped;
    Ok(Some(seal_blob(
        &mut payload,
        &remote.snapshot,
        &authority,
        local,
        remote,
    )?))
}

/// The recovery grace window (days): a soft-evicted team is retained — blob AND gossip
/// subscription — this long before it is hard-purged, so an eclipse-forged eviction
/// stays recoverable from the survivor's branch.
pub(crate) const EVICTION_GRACE_DAYS: i64 = 14;

/// The RFC3339 cutoff before which a soft-evicted team is past its recovery window and
/// should be hard-purged.
pub(crate) fn eviction_purge_cutoff() -> String {
    (chrono::Utc::now() - chrono::Duration::days(EVICTION_GRACE_DAYS)).to_rfc3339()
}

/// Handles eviction: the user's AGE key can no longer decrypt the team blob under the
/// authoritative branch, meaning the control-plane fold no longer lists us.
///
/// This is a **soft** eviction. A removed admin who kept the old data key can forge a
/// tombstone that removes an eclipsed victim; the victim cannot tell it apart from a
/// genuine removal (§2 — inherent). A hard delete here made that forgery a PERMANENT
/// partition: the victim dropped its blob and unsubscribed, so the survivor's
/// legitimate branch (which strikes the forged removal via remove-wins, its author
/// being the removed admin) could never reach it again. Instead we keep the blob (it
/// still lists us — we never adopted the tombstone) and the subscription, and only mark
/// the team evicted; recovery clears the mark ([`persist_and_emit`]), and a genuine
/// eviction that never recovers is hard-purged once the grace window elapses.
async fn handle_eviction(ctx: &HandlerCtx<'_>) -> crate::domain::teams::error::Result<()> {
    let now = crate::infra::now_rfc3339();
    // An eviction that cannot be recorded fails the reconciliation, which fetches the
    // tombstone again.
    ctx.team_repo.mark_evicted(ctx.team_id, &now).await?;
    log::info!(
        "[Sync] Soft-evicted from team {} — retaining blob + subscription for the \
         {}-day recovery window",
        ctx.team_id,
        EVICTION_GRACE_DAYS
    );

    ctx.emitter.emit_serialized(
        events::TEAM_EVICTED,
        &typed_events::TeamEvicted {
            team_id: ctx.team_id.to_string(),
        },
    );

    // Opportunistically hard-purge teams whose grace window has already elapsed.
    purge_expired_evictions(ctx).await;
    Ok(())
}

/// Hard-deletes teams soft-evicted longer than [`EVICTION_GRACE_DAYS`]: the recovery
/// window elapsed, so we drop the blob, the version tracker, and the gossip
/// subscription. Best-effort — a failure is logged and retried on the next sweep (this
/// runs on every eviction, and [`TeamRepository::evicted_before`] is also swept at
/// startup before re-subscription).
async fn purge_expired_evictions(ctx: &HandlerCtx<'_>) {
    let cutoff = eviction_purge_cutoff();
    let expired = match ctx.team_repo.evicted_before(&cutoff).await {
        Ok(ids) => ids,
        Err(e) => {
            log::warn!("[Sync] Failed to list expired evictions: {}", e);
            return;
        }
    };
    for id in expired {
        if let Err(e) = ctx.team_repo.delete(&id).await {
            log::error!("[Sync] Failed to purge expired evicted team {}: {}", id, e);
            continue;
        }
        ctx.blob_versions.write().await.remove(&id);
        if let Some(handle) = ctx.topics.write().await.remove(&id) {
            handle.cancel.cancel();
        }
        log::info!("[Sync] Purged team {} — eviction grace window elapsed", id);
    }
}

/// Re-announces the current local blob so that stale peers converge, under the version
/// that very blob signs, since peers discard a blob announced under another version. The
/// version recorded for its digest serves when there is one. Otherwise the version is read
/// from the blob once it authenticates, so that a blob no announcement recorded, such as
/// one persisted while its announcement failed or before sync started, still reaches peers.
async fn push_current_blob(ctx: &HandlerCtx<'_>) {
    let blob = match ctx.team_repo.get_blob(ctx.team_id).await {
        Ok(Some(b)) => b,
        _ => return,
    };
    let blob_hash = crypto::sha256_hex(blob.as_bytes());
    let recorded = ctx
        .blob_versions
        .read()
        .await
        .get(ctx.team_id)
        .and_then(|versions| versions.of(&blob_hash));
    let version = match recorded {
        Some(version) => version,
        None => match signed_version(ctx, &blob).await {
            Ok(version) => {
                ctx.blob_versions
                    .write()
                    .await
                    .entry(ctx.team_id.to_string())
                    .or_default()
                    .record(blob_hash, version);
                version
            }
            Err(e) => {
                log::warn!(
                    "[Sync] Skipping re-push for team {}: cannot read the version of its stored blob: {e}",
                    ctx.team_id
                );
                return;
            }
        },
    };

    // Jitter to avoid thundering herd on simultaneous peer reconnects. `publish` skips a
    // blob replaced meanwhile.
    super::sleep_jitter().await;

    match ctx.announcer().publish(&blob, version).await {
        Ok(false) => log::debug!(
            "[Sync] Skipped re-announcing a blob of team {} replaced meanwhile",
            ctx.team_id
        ),
        Ok(true) => log::info!(
            "[Sync] Re-announced blob v{} for team {} ({} bytes)",
            version,
            ctx.team_id,
            blob.len()
        ),
        Err(e) => log::warn!("[Sync] Re-push failed for team {}: {}", ctx.team_id, e),
    }
}

/// The version the stored blob `blob` of the team signs, read from that blob once it
/// authenticates against the genesis anchor of the team.
async fn signed_version(
    ctx: &HandlerCtx<'_>,
    blob: &str,
) -> crate::domain::teams::error::Result<u64> {
    let genesis = ctx
        .team_repo
        .get_trusted_genesis_hash(ctx.team_id)
        .await?
        .ok_or_else(|| TeamError::SignatureInvalid("the team has no genesis anchor".into()))?;
    Ok(envelope::decrypt_team_blob(blob, ctx.secret_key, &genesis)?.version)
}

/// Least time between the end of a round announcing the tombstones of a team and the start of
/// the next one.
const ROUND_SPACING: Duration = Duration::from_secs(1);

/// What the task announcing the removal tombstones of one team again owns. A neighbor that
/// connects, or a lag, asks it for a round, since the neighbor may be a device of a member
/// one of them removes.
struct TombstoneRounds {
    team_id: String,
    sender: GossipSender,
    published: PublishedBlobs,
    provider: EndpointId,
    signer: SigningKey,
    sequence: Arc<AnnouncementSequence>,
    versions: BlobVersions,
}

impl TombstoneRounds {
    /// Runs a round each time `requests` asks for one, one round at a time and at least
    /// [`ROUND_SPACING`] after the previous one, until `stop` fires. Requests made meanwhile
    /// leave a single pending one, so that neighbor churn starts rounds that far apart only.
    async fn run(self, requests: Arc<Notify>, stop: CancellationToken) {
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                () = requests.notified() => {}
            }
            let announcer = Announcer {
                team_id: &self.team_id,
                sender: &self.sender,
                published: &self.published,
                provider: self.provider,
                signer: &self.signer,
                sequence: &self.sequence,
                versions: &self.versions,
            };
            tokio::select! {
                () = stop.cancelled() => return,
                announced = announcer.announce_tombstones() => {
                    if let Err(e) = announced {
                        log::warn!(
                            "[Sync] Tombstone re-announce failed for team {}: {e}",
                            self.team_id
                        );
                    }
                }
            }
            tokio::select! {
                () = stop.cancelled() => return,
                () = tokio::time::sleep(ROUND_SPACING) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::teams::envelope::{DecryptedTeam, TeamPayload};
    use crate::domain::teams::model::{TeamMember, TeamRole};

    const SELF_PK: &str = "age1self";
    const OTHER_PK: &str = "age1other";

    fn member(public_key: &str) -> TeamMember {
        TeamMember {
            public_key: public_key.to_string(),
            name: "n".to_string(),
            role: TeamRole::Member,
            added_at: "2025-01-01T00:00:00Z".to_string(),
            signing_identity: format!("id-{public_key}"),
        }
    }

    /// Builds a decrypted view; `is_member` is derived from whether `SELF_PK` (the
    /// classify tests' "us") is in the member set, mirroring how the real decrypt sets
    /// it from the fold.
    fn decrypted(version: u64, member_pks: &[&str]) -> DecryptedTeam {
        DecryptedTeam {
            payload: TeamPayload {
                deployment_sites: vec![],
                site_secret_emissions: vec![],
                site_secret_incidents: vec![],
                retired_integrations: vec![],
                name: "T".to_string(),
                description: None,
                topic_id: None,
                integrations: vec![],
                servers: vec![],
                members: member_pks.iter().map(|pk| member(pk)).collect(),
                rotation_generation: 0,
            },
            snapshot: Vec::new(),
            is_admin: false,
            is_member: member_pks.contains(&SELF_PK),
            version,
            team_verifying_key: "vk".to_string(),
            team_signing_key: None,
            control_log: vec![],
        }
    }

    /// Bundles the signing key + control log into a [`BlobAuthority`].
    fn auth<'a>(
        signing_key: &'a ed25519_dalek::SigningKey,
        control_log: &'a [control::op::ControlOp],
        version: u64,
    ) -> envelope::BlobAuthority<'a> {
        envelope::BlobAuthority {
            signing_key,
            control_log,
            version,
        }
    }

    /// SECURITY: an undecryptable frame is fully attacker-controlled (its `blob`
    /// and `version` are outside the signed envelope) and must NEVER trigger
    /// eviction — otherwise a forged message deletes the whole team.
    #[test]
    fn undecryptable_frame_is_ignored_never_evicts() {
        let forged = Err(TeamError::Crypto("not even valid json".into()));
        assert!(matches!(
            classify_remote_frame(u64::MAX, forged),
            RemoteFrame::Ignore
        ));
    }

    /// A signature / genesis-anchor failure is also unauthenticated → ignore.
    #[test]
    fn signature_invalid_frame_is_ignored() {
        let bad = Err(TeamError::SignatureInvalid("forged".into()));
        assert!(matches!(
            classify_remote_frame(10, bad),
            RemoteFrame::Ignore
        ));
    }

    /// The signed version is authoritative: a frame announced under a version its blob
    /// does not sign is not reconciled, and keeps the version its blob signs.
    #[test]
    fn wire_version_mismatch_is_ignored() {
        let authentic = Ok(decrypted(5, &[SELF_PK, OTHER_PK]));
        assert!(matches!(
            classify_remote_frame(1000, authentic),
            RemoteFrame::Misversioned(5)
        ));
    }

    /// A frame whose folded member set no longer contains our age public key is flagged
    /// `SelfAbsent` (the genuine-vs-replayed-removal decision is the caller's, against
    /// our local log).
    #[test]
    fn authenticated_removal_is_flagged_self_absent() {
        let authentic = Ok(decrypted(5, &[OTHER_PK]));
        assert!(matches!(
            classify_remote_frame(5, authentic),
            RemoteFrame::SelfAbsent(_)
        ));
    }

    /// An authenticated, version-consistent frame for a current member proceeds.
    #[test]
    fn authenticated_consistent_frame_is_accepted() {
        let authentic = Ok(decrypted(5, &[SELF_PK, OTHER_PK]));
        assert!(matches!(
            classify_remote_frame(5, authentic),
            RemoteFrame::Accept(_)
        ));
    }

    /// End-to-end: a real tombstone built by an admin decrypts for the removed
    /// member and drives `classify_remote_frame` to `SelfAbsent` (the authenticated
    /// removal signal the eviction guard then acts on).
    #[test]
    fn real_tombstone_is_classified_self_absent() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);
        let removed_secret = crypto::test_helpers::generate_secret_key();
        let removed_pubkey = crypto::test_helpers::get_public_key(&removed_secret);

        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);
        // Post-removal members (the removed member is absent). The surviving admin
        // authors the control plane, so they hold the Admin role here.
        let mut admin = member(&admin_pubkey);
        admin.role = TeamRole::Admin;
        let members = vec![admin];
        let control_log = control::test_support::control_log(&members, &vk_b64);
        let anchor = control::test_support::genesis_hash(&control_log);

        let tombstone = envelope::create_tombstone_blob(
            &removed_pubkey,
            &members,
            "T",
            &auth(&signing_key, &control_log, 2),
        )
        .unwrap();

        let decrypt_result = envelope::decrypt_team_blob(&tombstone, &removed_secret, &anchor);
        assert!(matches!(
            classify_remote_frame(2, decrypt_result),
            RemoteFrame::SelfAbsent(_)
        ));
    }

    /// §9 anti-replay eviction guard: a replayed stale `RemoveMember` must NOT re-evict
    /// a member who was re-added since (the re-add is causally later, so it wins the
    /// union fold), while a genuine removal we have not applied still evicts.
    #[test]
    fn evicted_after_union_ignores_a_replayed_removal_of_a_readded_member() {
        use crate::domain::teams::control::op::{ControlOp, ControlOpKind};

        let (f_sk, f_vk) = crypto::signing_keypair_from_seed(&[1u8; 32]);
        let f_id = crypto::verifying_key_to_base64(&f_vk);
        let m_pk = "age-m";

        let add = |pk: &str, id: &str, role, parents| {
            ControlOp::signed(
                ControlOpKind::AddMember {
                    public_key: pk.to_string(),
                    signing_identity: id.to_string(),
                    role,
                },
                parents,
                &f_sk,
            )
        };
        let remove = |pk: &str, parents| {
            ControlOp::signed(
                ControlOpKind::RemoveMember {
                    public_key: pk.to_string(),
                },
                parents,
                &f_sk,
            )
        };

        // Genesis (founder admin) → AddMember(M) → RemoveMember(M): the "tombstone" log.
        let g = add("age-f", &f_id, TeamRole::Admin, vec![]);
        let add_m = add(
            m_pk,
            "id-m",
            TeamRole::Member,
            control::fold::heads(std::slice::from_ref(&g)),
        );
        let rm_m = remove(m_pk, control::fold::heads(&[g.clone(), add_m.clone()]));
        let tombstone_log = vec![g.clone(), add_m.clone(), rm_m.clone()];

        // A genuine removal we have NOT applied (our local log lacks the removal) → evict.
        let local_pre_removal = vec![g.clone(), add_m.clone()];
        assert!(
            evicted_after_union(&local_pre_removal, &tombstone_log, m_pk),
            "a removal not yet in our log resolves to evicted"
        );

        // M re-added AFTER the removal in our local log → a replay of the old tombstone
        // must NOT re-evict (the re-add is causally later and wins the union fold).
        let readd_m = add(
            m_pk,
            "id-m",
            TeamRole::Member,
            control::fold::heads(&tombstone_log),
        );
        let local_readded = vec![g, add_m, rm_m, readd_m];
        assert!(
            !evicted_after_union(&local_readded, &tombstone_log, m_pk),
            "a replayed removal must not re-evict a re-added member"
        );
    }

    /// Control-plane TOFU (#4) end-to-end: `decrypt_team_blob` enforces the pinned
    /// genesis anchor, so a frame decrypted against the matching anchor is `Accept`ed
    /// while one decrypted against a different pin (a re-rooted forgery) fails decrypt
    /// and `classify_remote_frame` ignores it.
    #[test]
    fn remote_frame_genesis_anchor_is_enforced() {
        let secret = crypto::test_helpers::generate_secret_key();
        let pubkey = crypto::test_helpers::get_public_key(&secret);
        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);

        let mut m = member(&pubkey);
        m.role = TeamRole::Admin;
        let members = vec![m];
        let control_log = control::test_support::control_log(&members, &vk_b64);
        let pinned = control::test_support::genesis_hash(&control_log);

        let payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members.clone(),
            rotation_generation: 0,
        };
        let snapshot = crate::domain::teams::crdt::snapshot_from_payload(&payload).unwrap();
        let blob = envelope::create_team_blob(
            &payload.members,
            &snapshot,
            &auth(&signing_key, &control_log, 1),
        )
        .unwrap();

        // Matching pinned genesis → decrypt verifies → Accept.
        assert!(
            matches!(
                classify_remote_frame(1, envelope::decrypt_team_blob(&blob, &secret, &pinned)),
                RemoteFrame::Accept(_)
            ),
            "matching genesis anchor accepts"
        );
        // A different pinned genesis → decrypt rejects → Ignore (never act on a forgery).
        assert!(
            matches!(
                classify_remote_frame(
                    1,
                    envelope::decrypt_team_blob(&blob, &secret, &"ab".repeat(32))
                ),
                RemoteFrame::Ignore
            ),
            "a mismatched genesis anchor is ignored"
        );
    }

    /// A merge is signed with the secret for the data key the unioned control log folds
    /// to, held by whichever side established it — so the merged blob verifies for every
    /// peer. If we hold neither matching key the merge errors (the frame is dropped, not
    /// signed unverifiably).
    #[test]
    fn merge_signing_material_picks_the_side_holding_the_folded_data_key() {
        let mut local = decrypted(5, &[SELF_PK]);
        local.team_signing_key = Some("local-sk".to_string());
        local.team_verifying_key = "local-vk".to_string();

        let mut remote = decrypted(5, &[SELF_PK]);
        remote.team_signing_key = Some("remote-sk".to_string());
        remote.team_verifying_key = "remote-vk".to_string();

        // Merged data key == remote's, and we hold it → sign with remote's key.
        assert_eq!(
            merge_signing_material("remote-vk", &local, &remote).unwrap(),
            "remote-sk"
        );
        // Merged data key == local's → sign with local's key.
        assert_eq!(
            merge_signing_material("local-vk", &local, &remote).unwrap(),
            "local-sk"
        );

        // The merged data key matches a side whose key we don't hold → error.
        remote.team_signing_key = None;
        assert!(merge_signing_material("remote-vk", &local, &remote).is_err());
        // A data key matching neither side → error.
        assert!(merge_signing_material("nobody-vk", &local, &remote).is_err());
    }

    /// A minimal unprovisioned server carrying app-managed keypairs (placeholder
    /// values the reconcile will regenerate).
    fn unprovisioned_server(id: &str) -> crate::domain::teams::model::Server {
        use crate::domain::teams::model::{Server, ServerStatus};
        Server {
            id: id.to_string(),
            name: id.to_string(),
            provider: None,
            ip: "203.0.113.9".to_string(),
            status: ServerStatus::Created,
            provider_server_id: None,
            integration_id: None,
            provisioning_integration_id: None,
            provider_ssh_key_id: None,
            username: Some("root".to_string()),
            port: Some(22),
            // A manual server (no provider): agent/password auth, never a stored
            // bootstrap key — so the merge-time reconcile regenerates its in-blob
            // keypairs AND settles it (nothing is deployed on a host to rotate over
            // the network, unlike a cloud server's bootstrap key — Phase D).
            password: Some("pw".to_string()),
            sudo_password: None,
            initial_private_key: None,
            initial_agent_public_key: None,
            managed_username: None,
            managed_private_key: Some("MPRIV".to_string()),
            managed_public_key: Some("MPUB".to_string()),
            admin_private_key: Some("APRIV".to_string()),
            admin_public_key: Some("APUB".to_string()),
            tunnel: None,
            dns_providers: vec![],
            rotated_generation: 0,
            rotation_in_progress: false,
            rotation_error: None,
            previous_initial_public: None,
            previous_managed_public: None,
            previous_admin_public: None,
            rotation: None,
            created_at: "2025-01-01T00:00:00Z".to_string(),
        }
    }

    /// END-TO-END of the concurrent-add-during-removal fix through the real signed
    /// merge path: [`build_merged_blob`] merges an admin's removal-opened window
    /// (no server X) with a concurrently-added unprovisioned server X, and the
    /// resulting **signed, decryptable** blob has X's exposed keys regenerated and
    /// X marked `Done`. Proves the merge-time reconcile is wired and its mutated
    /// payload is correctly folded back into the signed snapshot.
    #[test]
    fn build_merged_blob_reconciles_a_concurrently_added_server() {
        use crate::domain::teams::crdt;

        // An admin member whose age key decrypts the blob and unwraps the signing key.
        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_pk = crypto::test_helpers::get_public_key(&member_secret);
        let admin = TeamMember {
            public_key: member_pk,
            name: "a".to_string(),
            role: TeamRole::Admin,
            added_at: "2025-01-01T00:00:00Z".to_string(),
            signing_identity: String::new(),
        };

        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);

        let base_payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: vec![admin],
            rotation_generation: 0,
        };
        let base = crdt::snapshot_from_payload(&base_payload).unwrap();

        // Local branch: a removal advanced the rotation generation (X not visible).
        let mut local_payload = crdt::hydrate(&base).unwrap();
        local_payload.rotation_generation += 1;
        let local_snap = crdt::apply_onto(&base, &local_payload).unwrap();

        // Remote branch (offline admin): added an unprovisioned server X.
        let mut remote_payload = crdt::hydrate(&base).unwrap();
        remote_payload.servers.push(unprovisioned_server("X"));
        let exposed_admin_key = remote_payload.servers[0].admin_private_key.clone();
        let remote_snap = crdt::apply_onto(&base, &remote_payload).unwrap();

        // Both branches share the same single-genesis control log (same member set),
        // so the merge's `union` collapses to it and the merged blob folds cleanly.
        let control_log = control::test_support::control_log(&base_payload.members, &vk_b64);
        let anchor = control::test_support::genesis_hash(&control_log);
        let make_blob = |members: &[TeamMember], snap: &[u8]| {
            envelope::create_team_blob(members, snap, &auth(&signing_key, &control_log, 2)).unwrap()
        };
        let local_blob = make_blob(&local_payload.members, &local_snap);
        let remote_blob = make_blob(&remote_payload.members, &remote_snap);

        let local_dt = envelope::decrypt_team_blob(&local_blob, &member_secret, &anchor).unwrap();
        let remote_dt = envelope::decrypt_team_blob(&remote_blob, &member_secret, &anchor).unwrap();

        let (merged_blob, version) = build_merged_blob(&local_dt, &remote_dt)
            .unwrap()
            .expect("non-shallow histories merge completely");
        assert_eq!(version, 3, "merge version is max(local, remote) + 1");

        let merged = envelope::decrypt_team_blob(&merged_blob, &member_secret, &anchor).unwrap();
        assert_eq!(
            merged.payload.servers.len(),
            1,
            "X survives the signed merge"
        );
        let x = &merged.payload.servers[0];
        assert!(
            !x.is_exposed(merged.payload.rotation_generation),
            "X is caught up with the generation after the merge-time reconcile"
        );
        assert!(
            x.admin_private_key.as_deref() != exposed_admin_key.as_deref(),
            "the exposed admin key is no longer in the blob"
        );
    }

    // =========================================================================
    // SHALLOW-COMPACTION ADOPT-FALLBACK
    // =========================================================================

    /// The deterministic winner of an unmergeable (shallow-gap) divergence prefers
    /// the side with MORE member removals (higher rotation generation), so
    /// re-onboarding never silently un-revokes a removed member by adopting a
    /// lower-generation blob. It is symmetric: both peers pick the same winner.
    #[test]
    fn unmergeable_winner_prefers_higher_generation_and_is_symmetric() {
        let mut low = decrypted(5, &[SELF_PK]);
        low.payload.rotation_generation = 1;
        low.snapshot = b"aaaa".to_vec();
        let mut high = decrypted(5, &[SELF_PK]);
        high.payload.rotation_generation = 2;
        high.snapshot = b"bbbb".to_vec();

        assert!(unmergeable_winner_is_remote(&low, &high));
        assert!(!unmergeable_winner_is_remote(&high, &low));
    }

    /// With equal generation and version, the winner falls back to the snapshot
    /// hash — still deterministic and symmetric, so two peers converge on the same
    /// winner and never oscillate.
    #[test]
    fn unmergeable_winner_breaks_ties_symmetrically() {
        let mut a = decrypted(5, &[SELF_PK]);
        a.payload.rotation_generation = 3;
        a.snapshot = b"alpha".to_vec();
        let mut b = decrypted(5, &[SELF_PK]);
        b.payload.rotation_generation = 3;
        b.snapshot = b"beta".to_vec();

        assert_ne!(
            unmergeable_winner_is_remote(&a, &b),
            unmergeable_winner_is_remote(&b, &a),
            "exactly one side wins, and both peers agree — no oscillation"
        );
    }

    /// When compaction has dropped the history a divergent remote depends on,
    /// `build_merged_blob` returns `None` (refusing a lossy merge), so the admin
    /// path re-onboards onto a deterministic winner instead of signing a blob
    /// silently missing the remote's ops.
    #[test]
    fn build_merged_blob_reports_a_shallow_gap_as_unmergeable() {
        use crate::domain::teams::crdt;

        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_pk = crypto::test_helpers::get_public_key(&member_secret);
        let admin = TeamMember {
            public_key: member_pk,
            name: "a".to_string(),
            role: TeamRole::Admin,
            added_at: "2025-01-01T00:00:00Z".to_string(),
            signing_identity: String::new(),
        };
        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);

        let base_payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: vec![admin],
            rotation_generation: 0,
        };
        let early = crdt::snapshot_from_payload(&base_payload).unwrap();

        // Stale remote: branched at `early` and edited there.
        let mut stale_payload = crdt::hydrate(&early).unwrap();
        stale_payload.name = "stale-edit".to_string();
        let stale_snap = crdt::apply_onto(&early, &stale_payload).unwrap();

        // Local advanced far past `early` and compacted, dropping the stale
        // branch's dependency history.
        let mut advanced = early.clone();
        for i in 0..400 {
            let mut p = crdt::hydrate(&advanced).unwrap();
            p.description = Some(format!("e{i}"));
            advanced = crdt::apply_onto(&advanced, &p).unwrap();
        }
        let local_snap = crdt::compact(&advanced).unwrap();
        assert!(crdt::is_shallow(&local_snap).unwrap());

        let control_log = control::test_support::control_log(&base_payload.members, &vk_b64);
        let anchor = control::test_support::genesis_hash(&control_log);
        let make_blob = |snap: &[u8], v: u64| {
            envelope::create_team_blob(
                &base_payload.members,
                snap,
                &auth(&signing_key, &control_log, v),
            )
            .unwrap()
        };
        let local_dt =
            envelope::decrypt_team_blob(&make_blob(&local_snap, 5), &member_secret, &anchor)
                .unwrap();
        let stale_dt =
            envelope::decrypt_team_blob(&make_blob(&stale_snap, 2), &member_secret, &anchor)
                .unwrap();

        assert!(
            build_merged_blob(&local_dt, &stale_dt).unwrap().is_none(),
            "a shallow gap is unmergeable — the admin path re-onboards instead"
        );
    }

    /// Concurrent DUAL `RotateDataKey` (defect #8): the merge signs with the data key
    /// the UNIONED control log folds to (a deterministic sibling), so the merged blob
    /// decrypts for every peer instead of bricking under the fold-authoritative parity.
    /// The merging admin holds both branches' signing keys (admin on both), so whichever
    /// sibling the fold selects, `merge_signing_material` can sign it.
    #[test]
    fn build_merged_blob_signs_a_dual_rotation_with_the_folded_data_key() {
        use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};

        use crate::domain::teams::control::op::{ControlOp, ControlOpKind};

        // Real admin age key — build_merged_blob seals the outer envelope for it.
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
        let (id_sk, id_vk) = crypto::signing_keypair_from_seed(&[5u8; 32]);
        let id_b64 = crypto::verifying_key_to_base64(&id_vk);
        let mut admin = member(&admin_pk);
        admin.role = TeamRole::Admin;
        admin.signing_identity = id_b64.clone();

        // Shared prefix: genesis + initial RotateDataKey(vk0).
        let (_, vk0) = crypto::generate_signing_keypair().unwrap();
        let genesis = ControlOp::signed(
            ControlOpKind::AddMember {
                public_key: admin_pk.clone(),
                signing_identity: id_b64,
                role: TeamRole::Admin,
            },
            vec![],
            &id_sk,
        );
        let rot0 = ControlOp::signed(
            ControlOpKind::RotateDataKey {
                new_team_vk: crypto::verifying_key_to_base64(&vk0),
            },
            control::fold::heads(std::slice::from_ref(&genesis)),
            &id_sk,
        );
        let base_head = control::fold::heads(&[genesis.clone(), rot0.clone()]);

        // Two concurrent sibling rotations off the same head.
        let (sk_a, vk_a) = crypto::generate_signing_keypair().unwrap();
        let (sk_b, vk_b) = crypto::generate_signing_keypair().unwrap();
        let vk_a_b64 = crypto::verifying_key_to_base64(&vk_a);
        let vk_b_b64 = crypto::verifying_key_to_base64(&vk_b);
        let rot_a = ControlOp::signed(
            ControlOpKind::RotateDataKey {
                new_team_vk: vk_a_b64.clone(),
            },
            base_head.clone(),
            &id_sk,
        );
        let rot_b = ControlOp::signed(
            ControlOpKind::RotateDataKey {
                new_team_vk: vk_b_b64.clone(),
            },
            base_head,
            &id_sk,
        );

        // Concurrent-but-mergeable Loro snapshots off a shared base.
        let base_payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: vec![admin],
            rotation_generation: 0,
        };
        let base = crdt::snapshot_from_payload(&base_payload).unwrap();
        let mut lp = crdt::hydrate(&base).unwrap();
        lp.name = "L".to_string();
        let local_snap = crdt::apply_onto(&base, &lp).unwrap();
        let mut rp = crdt::hydrate(&base).unwrap();
        rp.description = Some("R".to_string());
        let remote_snap = crdt::apply_onto(&base, &rp).unwrap();

        // The admin holds BOTH sibling signing keys (admin on both branches).
        let local_dt = DecryptedTeam {
            payload: lp,
            snapshot: local_snap,
            is_admin: true,
            is_member: true,
            version: 5,
            team_verifying_key: vk_a_b64.clone(),
            team_signing_key: Some(BASE64.encode(sk_a.to_bytes())),
            control_log: vec![genesis.clone(), rot0.clone(), rot_a],
        };
        let remote_dt = DecryptedTeam {
            payload: rp,
            snapshot: remote_snap,
            is_admin: true,
            is_member: true,
            version: 5,
            team_verifying_key: vk_b_b64.clone(),
            team_signing_key: Some(BASE64.encode(sk_b.to_bytes())),
            control_log: vec![genesis.clone(), rot0, rot_b],
        };

        // The fold deterministically selects one sibling as the merged data key.
        let union = control::fold::union(&local_dt.control_log, &remote_dt.control_log);
        let folded_key = control::fold::resolve(&union)
            .state
            .data_key()
            .unwrap()
            .to_string();
        assert!(folded_key == vk_a_b64 || folded_key == vk_b_b64);
        let anchor = genesis.id().to_hex();

        let (merged_blob, _v) = build_merged_blob(&local_dt, &remote_dt)
            .unwrap()
            .expect("a dual rotation merges, signing with the folded data key");

        // The merged blob decrypts and its data key is the one the fold selected.
        let merged = envelope::decrypt_team_blob(&merged_blob, &admin_secret, &anchor).unwrap();
        assert_eq!(
            merged.team_verifying_key, folded_key,
            "the merge signs with the data key the unioned log folds to (no brick)"
        );

        // #8 end-to-end through the fork-authority gate: both original branches
        // converge onto the merge (never `RemoteStale`), and pushing the losing
        // original back at a converged peer is rejected instead of re-forking.
        for side in [&local_dt, &remote_dt] {
            let expected = if side.team_verifying_key == folded_key {
                ForkAuthority::Aligned
            } else {
                ForkAuthority::LocalSuperseded
            };
            assert_eq!(fork_authority(side, &merged), expected);
        }
        let loser = if folded_key == vk_a_b64 {
            &remote_dt
        } else {
            &local_dt
        };
        assert_eq!(fork_authority(&merged, loser), ForkAuthority::RemoteStale);
    }

    // =========================================================================
    // FORK AUTHORITY / ECLIPSE RECOVERY (#4 — the C1 regression tests)
    // =========================================================================

    /// The full eclipse scenario, materialized once: a v1 team (founder A1, admin A2,
    /// a victim), the survivor's legit branch (A2 removes A1 and rotates to K2), and
    /// the removed founder's SAME-GENESIS forged branch (evil rotation + an accomplice
    /// admitted as admin), plus an extension of the forged branch (the attacker keeps
    /// signing). All blobs are real and decryptable — the forged ones verify standalone
    /// by construction (§2: a never-informed peer cannot reject them).
    struct EclipseFixture {
        anchor: String,
        a1_secret: String,
        acc_secret: String,
        victim_secret: String,
        vk2_b64: String,
        blob_v1: String,
        legit_blob: String,
        evil_blob: String,
        evil_blob_extended: String,
    }

    fn eclipse_fixture(victim_role: TeamRole) -> EclipseFixture {
        use crate::domain::teams::control::op::{ControlOp, ControlOpKind};

        let a1_secret = crypto::test_helpers::generate_secret_key();
        let a1_pk = crypto::test_helpers::get_public_key(&a1_secret);
        let a2_secret = crypto::test_helpers::generate_secret_key();
        let a2_pk = crypto::test_helpers::get_public_key(&a2_secret);
        let victim_secret = crypto::test_helpers::generate_secret_key();
        let victim_pk = crypto::test_helpers::get_public_key(&victim_secret);
        let acc_secret = crypto::test_helpers::generate_secret_key();
        let acc_pk = crypto::test_helpers::get_public_key(&acc_secret);

        let (a1_id_sk, a1_id_vk) = crypto::signing_keypair_from_seed(&[0xA1; 32]);
        let a1_id = crypto::verifying_key_to_base64(&a1_id_vk);
        let (a2_id_sk, a2_id_vk) = crypto::signing_keypair_from_seed(&[0xA2; 32]);
        let a2_id = crypto::verifying_key_to_base64(&a2_id_vk);

        let (sk1, vk1) = crypto::generate_signing_keypair().unwrap();
        let vk1_b64 = crypto::verifying_key_to_base64(&vk1);
        let (sk2, vk2) = crypto::generate_signing_keypair().unwrap();
        let vk2_b64 = crypto::verifying_key_to_base64(&vk2);
        let (evil_sk, evil_vk) = crypto::generate_signing_keypair().unwrap();
        let (evil2_sk, evil2_vk) = crypto::generate_signing_keypair().unwrap();

        let add = |sk: &ed25519_dalek::SigningKey, pk: &str, id: &str, role, parents| {
            ControlOp::signed(
                ControlOpKind::AddMember {
                    public_key: pk.to_string(),
                    signing_identity: id.to_string(),
                    role,
                },
                parents,
                sk,
            )
        };
        let rotate = |sk: &ed25519_dalek::SigningKey, vk: &ed25519_dalek::VerifyingKey, parents| {
            ControlOp::signed(
                ControlOpKind::RotateDataKey {
                    new_team_vk: crypto::verifying_key_to_base64(vk),
                },
                parents,
                sk,
            )
        };

        // v1: A1 founds, adds A2 (admin) + the victim, rotates in K1.
        let g = add(&a1_id_sk, &a1_pk, &a1_id, TeamRole::Admin, vec![]);
        let add_a2 = add(
            &a1_id_sk,
            &a2_pk,
            &a2_id,
            TeamRole::Admin,
            control::fold::heads(std::slice::from_ref(&g)),
        );
        let add_v = add(
            &a1_id_sk,
            &victim_pk,
            "id-victim",
            victim_role,
            control::fold::heads(&[g.clone(), add_a2.clone()]),
        );
        let rot1 = rotate(
            &a1_id_sk,
            &vk1,
            control::fold::heads(&[g.clone(), add_a2.clone(), add_v.clone()]),
        );
        let v1_log = vec![g, add_a2, add_v, rot1];
        let anchor = control::test_support::genesis_hash(&v1_log);

        let mut a1_m = member(&a1_pk);
        a1_m.role = TeamRole::Admin;
        let mut a2_m = member(&a2_pk);
        a2_m.role = TeamRole::Admin;
        let mut victim_m = member(&victim_pk);
        victim_m.role = victim_role;
        let members_v1 = vec![a1_m.clone(), a2_m.clone(), victim_m.clone()];

        let payload_v1 = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "Team".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members_v1.clone(),
            rotation_generation: 0,
        };
        let base_snap = crdt::snapshot_from_payload(&payload_v1).unwrap();
        let blob_v1 =
            envelope::create_team_blob(&members_v1, &base_snap, &auth(&sk1, &v1_log, 1)).unwrap();
        assert_eq!(
            envelope::decrypt_team_blob(&blob_v1, &victim_secret, &anchor)
                .unwrap()
                .team_verifying_key,
            vk1_b64
        );

        // Legit branch: A2 removes A1 and rotates to K2.
        let rm_a1 = ControlOp::signed(
            ControlOpKind::RemoveMember {
                public_key: a1_pk.clone(),
            },
            control::fold::heads(&v1_log),
            &a2_id_sk,
        );
        let rot2 = rotate(&a2_id_sk, &vk2, vec![rm_a1.id()]);
        let mut legit_log = v1_log.clone();
        legit_log.extend([rm_a1, rot2]);

        let members_v2 = vec![a2_m, victim_m];
        let mut legit_payload = payload_v1.clone();
        legit_payload.members = members_v2.clone();
        legit_payload.rotation_generation = 1;
        let legit_snap = crdt::apply_onto(&base_snap, &legit_payload).unwrap();
        let legit_blob =
            envelope::create_team_blob(&members_v2, &legit_snap, &auth(&sk2, &legit_log, 2))
                .unwrap();

        // Forged branch (same genesis): the removed founder rotates to a key they
        // control and admits an accomplice as admin — both valid in the pre-removal
        // causal context their branch forks from.
        let rot_evil = rotate(&a1_id_sk, &evil_vk, control::fold::heads(&v1_log));
        let add_acc = add(
            &a1_id_sk,
            &acc_pk,
            "id-acc",
            TeamRole::Admin,
            vec![rot_evil.id()],
        );
        let mut evil_log = v1_log;
        evil_log.extend([rot_evil, add_acc]);

        let mut acc_m = member(&acc_pk);
        acc_m.role = TeamRole::Admin;
        let mut evil_payload = payload_v1.clone();
        evil_payload.members = vec![a1_m, acc_m];
        evil_payload.members.extend(members_v1[1..].iter().cloned());
        let evil_members = evil_payload.members.clone();
        let evil_snap = crdt::apply_onto(&base_snap, &evil_payload).unwrap();
        let evil_blob =
            envelope::create_team_blob(&evil_members, &evil_snap, &auth(&evil_sk, &evil_log, 2))
                .unwrap();

        // The attacker keeps extending their branch (a re-capture attempt).
        let rot_evil2 = rotate(&a1_id_sk, &evil2_vk, control::fold::heads(&evil_log));
        let mut evil_log_extended = evil_log;
        evil_log_extended.push(rot_evil2);
        let evil_blob_extended = envelope::create_team_blob(
            &evil_members,
            &evil_snap,
            &auth(&evil2_sk, &evil_log_extended, 3),
        )
        .unwrap();

        EclipseFixture {
            anchor,
            a1_secret,
            acc_secret,
            victim_secret,
            vk2_b64,
            blob_v1,
            legit_blob,
            evil_blob,
            evil_blob_extended,
        }
    }

    /// [`fork_authority`] verdicts: same-branch views are `Aligned`; a view whose
    /// key loses the unioned fold is `RemoteStale`/`LocalSuperseded` depending on
    /// the side; two views that both lose fail closed as `Unresolved`.
    #[test]
    fn fork_authority_classifies_the_control_plane_fork() {
        let fx = eclipse_fixture(TeamRole::Member);
        let view =
            |blob: &str| envelope::decrypt_team_blob(blob, &fx.victim_secret, &fx.anchor).unwrap();
        let v1 = view(&fx.blob_v1);
        let legit = view(&fx.legit_blob);

        assert_eq!(fork_authority(&v1, &v1), ForkAuthority::Aligned);
        assert_eq!(
            fork_authority(&v1, &legit),
            ForkAuthority::LocalSuperseded,
            "a peer that missed the rotation converges onto the rotated branch"
        );
        assert_eq!(
            fork_authority(&legit, &v1),
            ForkAuthority::RemoteStale,
            "a stale frame is never adopted over the rotated branch"
        );

        // Neither side signing with the union's key fails closed.
        let mut junk_a = view(&fx.blob_v1);
        junk_a.team_verifying_key = "junk-a".to_string();
        let mut junk_b = view(&fx.blob_v1);
        junk_b.team_verifying_key = "junk-b".to_string();
        assert_eq!(fork_authority(&junk_a, &junk_b), ForkAuthority::Unresolved);
    }

    /// THE #4 (eclipse / anti-rollback) regression test — C1, reframed from the
    /// retired standalone-decrypt `eclipse_4` test (§2: a never-informed peer CANNOT
    /// reject the forged branch; what must hold is RECOVERY). A victim eclipsed onto
    /// the removed founder's forged branch, upon receiving the survivor's branch,
    /// re-converges onto it: remove-wins invalidates the attacker's post-removal ops,
    /// the re-injected admin and his accomplice disappear, the data key is the
    /// survivor's — and once recovered, no replay or extension of the forged branch
    /// is ever adopted again. The capture is transient, not permanent.
    #[test]
    fn eclipse_recovery_reconverges_onto_the_survivors_branch() {
        let fx = eclipse_fixture(TeamRole::Member);
        let view =
            |blob: &str| envelope::decrypt_team_blob(blob, &fx.victim_secret, &fx.anchor).unwrap();

        // §2 — the inherent window: the forged same-genesis blob decrypts and
        // verifies standalone for the never-informed victim, and the gate lets the
        // victim follow the only branch it knows.
        let v1 = view(&fx.blob_v1);
        let evil = view(&fx.evil_blob);
        assert_ne!(evil.team_verifying_key, fx.vk2_b64);
        assert_eq!(
            fork_authority(&v1, &evil),
            ForkAuthority::LocalSuperseded,
            "the eclipse window is open — the victim transiently adopts the forgery"
        );

        // RECOVERY (§7): the survivor's branch arrives; the union folds with
        // remove-wins, the forged branch loses, and the victim converges onto the
        // legit branch (a non-admin adopts it verbatim).
        let legit = view(&fx.legit_blob);
        assert_eq!(
            fork_authority(&evil, &legit),
            ForkAuthority::LocalSuperseded,
            "the eclipsed victim re-converges onto the survivor's branch"
        );

        // Once recovered, the victim holds the removal proof: neither a replay of
        // the forged blob nor a freshly-extended forged branch is ever adopted.
        assert_eq!(
            fork_authority(&legit, &evil),
            ForkAuthority::RemoteStale,
            "re-pushing the forged blob can no longer re-capture the victim"
        );
        let evil_extended = view(&fx.evil_blob_extended);
        assert_eq!(
            fork_authority(&legit, &evil_extended),
            ForkAuthority::RemoteStale,
            "extending the forged branch does not help the attacker either"
        );

        // The converged authority: the survivor's key, no re-injected admin, no
        // accomplice.
        let union = control::fold::union(&evil.control_log, &legit.control_log);
        let resolution = control::fold::resolve(&union);
        assert_eq!(resolution.state.data_key(), Some(fx.vk2_b64.as_str()));
        let a1_pk = crypto::test_helpers::get_public_key(&fx.a1_secret);
        let acc_pk = crypto::test_helpers::get_public_key(&fx.acc_secret);
        assert!(resolution.state.member(&a1_pk).is_none(), "attacker gone");
        assert!(
            resolution.state.member(&acc_pk).is_none(),
            "accomplice gone"
        );
    }

    /// An eclipsed ADMIN recovers through the signed merge: [`build_merged_blob`]
    /// unions the two logs, signs with the surviving branch's key, and — because the
    /// data-plane member list drives the age RECIPIENTS — must align that list with
    /// the folded authority: the removed founder and his forged accomplice are
    /// excluded from the merged blob and can no longer decrypt it.
    #[test]
    fn recovering_admin_merge_excludes_the_forged_members() {
        let fx = eclipse_fixture(TeamRole::Admin);
        let view =
            |blob: &str| envelope::decrypt_team_blob(blob, &fx.victim_secret, &fx.anchor).unwrap();

        let local = view(&fx.evil_blob);
        assert!(
            local.team_signing_key.is_some(),
            "the eclipsed admin holds the forged branch's key — realism check"
        );
        let remote = view(&fx.legit_blob);

        let (merged_blob, _v) = build_merged_blob(&local, &remote)
            .unwrap()
            .expect("the two branches merge losslessly");
        let merged = view(&merged_blob);

        assert_eq!(
            merged.team_verifying_key, fx.vk2_b64,
            "the merge signs with the surviving branch's key"
        );
        let a1_pk = crypto::test_helpers::get_public_key(&fx.a1_secret);
        let acc_pk = crypto::test_helpers::get_public_key(&fx.acc_secret);
        assert!(
            !merged.payload.members.iter().any(|m| m.public_key == a1_pk),
            "the re-injected admin is not in the merged member list"
        );
        assert!(
            !merged
                .payload
                .members
                .iter()
                .any(|m| m.public_key == acc_pk),
            "the forged accomplice is not in the merged member list"
        );
        assert!(
            envelope::decrypt_team_blob(&merged_blob, &fx.a1_secret, &fx.anchor).is_err(),
            "the removed admin is no longer an age recipient of the merged blob"
        );
        assert!(
            envelope::decrypt_team_blob(&merged_blob, &fx.acc_secret, &fx.anchor).is_err(),
            "neither is the accomplice"
        );
    }

    /// Headline of the adversarial review: when an unmergeable shallow gap divergence
    /// has the loser carrying a member REMOVAL the winner lacks, the winner must NOT
    /// adopt verbatim (that would re-admit the removed member). `build_winner_blob`
    /// preserves the removal (remove-wins) and accumulates the generation, and is a
    /// no-op when there is no extra removal to apply.
    #[test]
    fn unmergeable_winner_preserves_a_concurrent_removal() {
        use crate::domain::teams::crdt;

        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
        let admin = TeamMember {
            public_key: admin_pk,
            name: "admin".to_string(),
            role: TeamRole::Admin,
            added_at: "2025-01-01T00:00:00Z".to_string(),
            signing_identity: String::new(),
        };
        let kept_pk =
            crypto::test_helpers::get_public_key(&crypto::test_helpers::generate_secret_key());
        let removed_pk =
            crypto::test_helpers::get_public_key(&crypto::test_helpers::generate_secret_key());

        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);

        // One shared single-genesis control log over the superset of members, so every
        // branch's blob folds cleanly and `build_winner_blob`'s `union` collapses
        // to it (the divergence under test is data-plane membership, not the log).
        let superset = vec![admin.clone(), member(&kept_pk), member(&removed_pk)];
        let control_log = control::test_support::control_log(&superset, &vk_b64);
        let anchor = control::test_support::genesis_hash(&control_log);
        // Each member list pins the founder's identity as the control log does, as the
        // list of a written blob always does.
        let admin = TeamMember {
            signing_identity: control::fold::resolve(&control_log)
                .state
                .member(&admin.public_key)
                .unwrap()
                .signing_identity
                .clone(),
            ..admin
        };
        let decrypted_team = |members: Vec<TeamMember>, generation: u64| {
            let payload = TeamPayload {
                deployment_sites: vec![],
                site_secret_emissions: vec![],
                site_secret_incidents: vec![],
                retired_integrations: vec![],
                name: "T".to_string(),
                description: None,
                topic_id: None,
                integrations: vec![],
                servers: vec![],
                members,
                rotation_generation: generation,
            };
            let snap = crdt::snapshot_from_payload(&payload).unwrap();
            let blob = envelope::create_team_blob(
                &payload.members,
                &snap,
                &auth(&signing_key, &control_log, generation.max(1)),
            )
            .unwrap();
            envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap()
        };

        // Winner A still lists `removed` (its own gen-1 removal was of someone else);
        // loser B removed `removed` (gen 1). Both removals must survive.
        let local = decrypted_team(
            vec![admin.clone(), member(&kept_pk), member(&removed_pk)],
            1,
        );
        let remote = decrypted_team(vec![admin.clone(), member(&kept_pk)], 1);

        let (blob, version) = build_winner_blob(&local, &remote)
            .unwrap()
            .expect("the remote removed a member the winner still lists");
        assert_eq!(version, 2, "max(1, 1) + 1");

        let reconciled = envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap();
        assert!(
            !reconciled
                .payload
                .members
                .iter()
                .any(|m| m.public_key == removed_pk),
            "the loser's removal is preserved (remove-wins), not silently undone"
        );
        assert_eq!(
            reconciled.payload.rotation_generation, 2,
            "the generation accumulates the recovered removal"
        );

        // No extra removal to apply → None (the caller keeps and re-pushes its blob).
        let symmetric = decrypted_team(vec![admin, member(&kept_pk), member(&removed_pk)], 1);
        assert!(
            build_winner_blob(&local, &symmetric).unwrap().is_none(),
            "no member missing from the remote → nothing to reconcile"
        );
    }

    /// Emissions and incidents are additive, immutable records (ADR 0023). When an
    /// unmergeable shallow gap separates two devices, neither may lose the other's: a
    /// dropped incident would let a compromised site publish again. The winner carries
    /// the loser's records into its re-signed blob, and a loser holding records the
    /// winner lacks re-signs them onto the winner's snapshot, as a descendant the
    /// winner merges without meeting the gap again.
    #[test]
    fn unmergeable_reconciliation_carries_site_secret_records_both_ways() {
        use crate::domain::servers::deployment::secrets::{
            IncidentCoverage, IncidentKind, SecretEmission, SecretIncident,
        };
        use crate::domain::teams::crdt;

        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin = TeamMember {
            public_key: crypto::test_helpers::get_public_key(&admin_secret),
            name: "admin".to_string(),
            role: TeamRole::Admin,
            added_at: "2025-01-01T00:00:00Z".to_string(),
            signing_identity: String::new(),
        };
        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);
        let control_log = control::test_support::control_log(std::slice::from_ref(&admin), &vk_b64);
        let anchor = control::test_support::genesis_hash(&control_log);

        let site = "11111111-1111-4111-8111-111111111111";
        let emission: SecretEmission = serde_json::from_value(serde_json::json!({
            "id": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
            "siteId": site,
            "value": "a".repeat(64),
            "teamGeneration": 0,
            "incidentIds": [],
            "parents": [],
        }))
        .unwrap();
        let incident = SecretIncident {
            id: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb".to_string(),
            coverage: IncidentCoverage::Site(site.to_string()),
            kind: IncidentKind::Disclosure,
        };
        let decrypted_team =
            |name: &str, emissions: Vec<SecretEmission>, incidents: Vec<SecretIncident>| {
                let payload = TeamPayload {
                    deployment_sites: vec![],
                    site_secret_emissions: emissions,
                    site_secret_incidents: incidents,
                    retired_integrations: Vec::new(),
                    name: name.to_string(),
                    description: None,
                    topic_id: None,
                    integrations: vec![],
                    servers: vec![],
                    members: vec![admin.clone()],
                    rotation_generation: 0,
                };
                let snap = crdt::snapshot_from_payload(&payload).unwrap();
                let blob = envelope::create_team_blob(
                    &payload.members,
                    &snap,
                    &auth(&signing_key, &control_log, 1),
                )
                .unwrap();
                envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap()
            };
        let winner = decrypted_team("winner", vec![], vec![]);
        let loser = decrypted_team("loser", vec![emission.clone()], vec![incident.clone()]);

        let (blob, _) = build_winner_blob(&winner, &loser)
            .unwrap()
            .expect("the loser holds site-secret records the winner lacks");
        let reconciled = envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap();
        assert_eq!(reconciled.payload.name, "winner");
        assert_eq!(
            reconciled.payload.site_secret_emissions,
            vec![emission.clone()]
        );
        assert_eq!(
            reconciled.payload.site_secret_incidents,
            vec![incident.clone()]
        );
        assert_eq!(
            reconciled.payload.rotation_generation, 0,
            "carrying immutable records revokes no member"
        );

        let (blob, _) = build_loser_blob(&loser, &winner)
            .unwrap()
            .expect("the loser keeps its site-secret records instead of adopting the winner");
        let carried = envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap();
        assert_eq!(carried.payload.name, "winner");
        assert_eq!(carried.payload.site_secret_emissions, vec![emission]);
        assert_eq!(carried.payload.site_secret_incidents, vec![incident]);
        assert!(
            matches!(
                crdt::compare(&winner.snapshot, &carried.snapshot).unwrap(),
                crdt::Causality::RemoteNewer
            ),
            "the carried blob descends from the winner"
        );
        assert!(
            build_loser_blob(&winner, &reconciled).unwrap().is_none(),
            "a loser holding nothing new adopts the winner verbatim"
        );
    }

    /// Two shallow branches each removed a different member at the same generation,
    /// and the loser also holds an incident the winner lacks. The loser's re-signed
    /// blob revokes both members, so it must also advance the generation for the
    /// removal only it carries, as the winner's own reconciliation does.
    #[test]
    fn loser_blob_advances_the_generation_for_a_removal_only_it_carries() {
        use crate::domain::servers::deployment::secrets::{
            IncidentCoverage, IncidentKind, SecretIncident,
        };
        use crate::domain::teams::crdt;

        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin = TeamMember {
            public_key: crypto::test_helpers::get_public_key(&admin_secret),
            name: "admin".to_string(),
            role: TeamRole::Admin,
            added_at: "2025-01-01T00:00:00Z".to_string(),
            signing_identity: String::new(),
        };
        let first_pk =
            crypto::test_helpers::get_public_key(&crypto::test_helpers::generate_secret_key());
        let second_pk =
            crypto::test_helpers::get_public_key(&crypto::test_helpers::generate_secret_key());
        let (founder_sk, founder_vk) = crypto::generate_signing_keypair().unwrap();
        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();

        // One shared history, then each branch removes a different member.
        let mut base = vec![op(
            ControlOpKind::AddMember {
                public_key: admin.public_key.clone(),
                signing_identity: crypto::verifying_key_to_base64(&founder_vk),
                role: TeamRole::Admin,
            },
            vec![],
            &founder_sk,
        )];
        for pk in [&first_pk, &second_pk] {
            let parents = vec![base.last().unwrap().id()];
            base.push(add_op(
                pk,
                &format!("id-{pk}"),
                TeamRole::Member,
                parents,
                &founder_sk,
            ));
        }
        let parents = vec![base.last().unwrap().id()];
        base.push(op(
            ControlOpKind::RotateDataKey {
                new_team_vk: crypto::verifying_key_to_base64(&verifying_key),
            },
            parents,
            &founder_sk,
        ));
        let anchor = control::test_support::genesis_hash(&base);
        let removing = |public_key: &str| {
            let mut log = base.clone();
            let parents = vec![log.last().unwrap().id()];
            log.push(op(
                ControlOpKind::RemoveMember {
                    public_key: public_key.to_string(),
                },
                parents,
                &founder_sk,
            ));
            log
        };
        let branch = |log: &[ControlOp], kept: &str, incidents: Vec<SecretIncident>| {
            let payload = TeamPayload {
                deployment_sites: vec![],
                site_secret_emissions: vec![],
                site_secret_incidents: incidents,
                retired_integrations: Vec::new(),
                name: "T".to_string(),
                description: None,
                topic_id: None,
                integrations: vec![],
                servers: vec![],
                members: vec![admin.clone(), member(kept)],
                rotation_generation: 1,
            };
            let snap = crdt::snapshot_from_payload(&payload).unwrap();
            let blob =
                envelope::create_team_blob(&payload.members, &snap, &auth(&signing_key, log, 1))
                    .unwrap();
            envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap()
        };
        let incident = SecretIncident {
            id: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb".to_string(),
            coverage: IncidentCoverage::Site("11111111-1111-4111-8111-111111111111".to_string()),
            kind: IncidentKind::Disclosure,
        };
        let winner = branch(&removing(&first_pk), &second_pk, vec![]);
        let loser = branch(&removing(&second_pk), &first_pk, vec![incident]);

        let (blob, _) = build_loser_blob(&loser, &winner)
            .unwrap()
            .expect("the loser holds an incident the winner lacks");
        let carried = envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap();
        assert!(
            carried
                .payload
                .members
                .iter()
                .all(|m| m.public_key != first_pk && m.public_key != second_pk),
            "each branch's removal revokes its member"
        );
        assert_eq!(
            carried.payload.rotation_generation, 2,
            "the removal only the loser carried advances the generation"
        );
    }

    /// #6 — CONFIDENTIALITY fail-closed on the shallow-gap path: a member the folded
    /// control plane REJECTS but BOTH data planes still list (a CRDT-resurrected entry)
    /// must be clamped out of the sealed blob's age recipients — even though the retain
    /// step drops no one (both sides agree on the member list). Before the fix the
    /// `dropped == 0` early-return ran BEFORE the fold clamp, so `build_winner_blob`
    /// returned `None` and the caller re-pushed a local blob that still encrypted for the
    /// rejected member.
    #[test]
    fn build_winner_blob_clamps_a_fold_rejected_recipient() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
        let ghost_secret = crypto::test_helpers::generate_secret_key();
        let ghost_pk = crypto::test_helpers::get_public_key(&ghost_secret);

        let (a_id_sk, a_id_vk) = crypto::signing_keypair_from_seed(&[11u8; 32]);
        let a_id = crypto::verifying_key_to_base64(&a_id_vk);
        let (vk_sk, vk) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&vk);

        // Control log: A founds + rotates to vk, admits GHOST, then removes GHOST — so
        // the fold lists ONLY A, with data key vk.
        let g = add_op(&admin_pk, &a_id, TeamRole::Admin, vec![], &a_id_sk);
        let rot0 = op(
            ControlOpKind::RotateDataKey {
                new_team_vk: vk_b64.clone(),
            },
            control::fold::heads(std::slice::from_ref(&g)),
            &a_id_sk,
        );
        let add_ghost = add_op(
            &ghost_pk,
            "id-ghost",
            TeamRole::Member,
            control::fold::heads(&[g.clone(), rot0.clone()]),
            &a_id_sk,
        );
        let rm_ghost = op(
            ControlOpKind::RemoveMember {
                public_key: ghost_pk.clone(),
            },
            control::fold::heads(&[g.clone(), rot0.clone(), add_ghost.clone()]),
            &a_id_sk,
        );
        let control_log = vec![g.clone(), rot0, add_ghost, rm_ghost];
        let anchor = g.id().to_hex();
        assert!(
            control::fold::resolve(&control_log)
                .state
                .member(&ghost_pk)
                .is_none(),
            "the fold rejects GHOST"
        );

        // BOTH data planes still list GHOST (a resurrected entry the retain won't drop).
        let mut admin_m = member(&admin_pk);
        admin_m.role = TeamRole::Admin;
        admin_m.signing_identity = a_id.clone();
        let members = vec![admin_m, member(&ghost_pk)];
        let payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members.clone(),
            rotation_generation: 4,
        };
        let snapshot = crdt::snapshot_from_payload(&payload).unwrap();

        let view = |signing: bool| DecryptedTeam {
            payload: payload.clone(),
            snapshot: snapshot.clone(),
            is_admin: true,
            is_member: true,
            version: 3,
            team_verifying_key: vk_b64.clone(),
            team_signing_key: signing.then(|| {
                use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
                BASE64.encode(vk_sk.to_bytes())
            }),
            control_log: control_log.clone(),
        };
        let local = view(true);
        let remote = view(false);

        // Retain drops no one (both list the same members), but the fold clamp drops
        // GHOST → a blob IS produced (not None), with the generation advanced.
        let (blob, _version) = build_winner_blob(&local, &remote)
            .unwrap()
            .expect("the fold-rejected member must force a clamped blob, not a None re-push");

        let sealed = envelope::decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap();
        assert!(
            !sealed
                .payload
                .members
                .iter()
                .any(|m| m.public_key == ghost_pk),
            "GHOST is clamped out of the sealed member list"
        );
        assert_eq!(
            sealed.payload.rotation_generation, 5,
            "the align-drop advances the rotation generation (was 4, +1 for GHOST)"
        );
        assert!(
            envelope::decrypt_team_blob(&blob, &ghost_secret, &anchor).is_err(),
            "GHOST is no longer an age recipient of the sealed blob (confidentiality)"
        );
    }

    // =========================================================================
    // RECONCILE DECISION COMPOSITION (#4/#5/#11/#12)
    // =========================================================================

    use crate::domain::teams::control::op::{ControlOp, ControlOpKind};

    /// A signed control op with heads-derived parents, for building composition
    /// fixtures without going through the full blob round-trip.
    fn op(
        kind: ControlOpKind,
        parents: Vec<control::op::OpHash>,
        sk: &ed25519_dalek::SigningKey,
    ) -> ControlOp {
        ControlOp::signed(kind, parents, sk)
    }

    fn add_op(
        pk: &str,
        id: &str,
        role: TeamRole,
        parents: Vec<control::op::OpHash>,
        sk: &ed25519_dalek::SigningKey,
    ) -> ControlOp {
        op(
            ControlOpKind::AddMember {
                public_key: pk.to_string(),
                signing_identity: id.to_string(),
                role,
            },
            parents,
            sk,
        )
    }

    /// Assembles a decrypted view from a control log + snapshot; `team_verifying_key`
    /// is set to whatever data key the log folds to (a self-consistent blob), unless
    /// overridden, so `fork_authority` sees realistic inputs.
    fn view(
        control_log: Vec<ControlOp>,
        snapshot: Vec<u8>,
        is_admin: bool,
        vk_override: Option<&str>,
    ) -> DecryptedTeam {
        let folded = control::fold::resolve(&control_log)
            .state
            .data_key()
            .map(str::to_string)
            .unwrap_or_default();
        DecryptedTeam {
            payload: TeamPayload {
                deployment_sites: vec![],
                site_secret_emissions: vec![],
                site_secret_incidents: vec![],
                retired_integrations: vec![],
                name: "T".to_string(),
                description: None,
                topic_id: None,
                integrations: vec![],
                servers: vec![],
                members: vec![],
                rotation_generation: 0,
            },
            snapshot,
            is_admin,
            is_member: true,
            version: 1,
            team_verifying_key: vk_override.map(str::to_string).unwrap_or(folded),
            team_signing_key: None,
            control_log,
        }
    }

    /// #4 — the composition runs the fork-authority GATE before `crdt::compare`. The
    /// eclipse fixture materializes a real fork: the eclipsed victim's forged branch
    /// (`evil`) LOST to the survivor's (`legit`), so regardless of the data-plane
    /// causality the decision must be to converge onto the survivor (never adopt the
    /// forgery, never re-push the loser as authoritative). And the reverse — a stale
    /// frame carrying the losing branch — is kept-and-re-pushed, not adopted.
    #[test]
    fn decide_reconcile_gates_fork_authority_before_crdt() {
        let fx = eclipse_fixture(TeamRole::Member);
        let v =
            |blob: &str| envelope::decrypt_team_blob(blob, &fx.victim_secret, &fx.anchor).unwrap();
        let v1 = v(&fx.blob_v1);
        let evil = v(&fx.evil_blob);
        let legit = v(&fx.legit_blob);

        // Our branch lost the fork → converge onto the survivor (§7 recovery), even
        // though nothing about the data-plane version vectors was consulted.
        assert_eq!(
            decide_reconcile("t", &evil, &legit).unwrap(),
            ReconcileAction::ConvergeOntoRemote,
            "an eclipsed peer converges onto the survivor's branch"
        );
        // The remote frame carries the losing branch → keep ours, re-push so it recovers.
        assert_eq!(
            decide_reconcile("t", &legit, &evil).unwrap(),
            ReconcileAction::KeepAndRepush,
            "a stale/forged frame is never adopted over the surviving branch"
        );
        // Same authority, identical history → keep quiet.
        assert_eq!(
            decide_reconcile("t", &v1, &v1).unwrap(),
            ReconcileAction::KeepQuiet
        );
    }

    /// #5 — an ALIGNED fork whose remote data plane is causally newer but does NOT
    /// carry every local control op must CONVERGE (union + re-sign), never adopt
    /// verbatim: adopting would silently drop the local-only op (here a `RemoveMember`).
    /// When the remote log does cover ours, the verbatim adoption is safe.
    #[test]
    fn decide_reconcile_converges_when_the_remote_log_does_not_cover_ours() {
        let (f_sk, f_vk) = crypto::signing_keypair_from_seed(&[1u8; 32]);
        let f_id = crypto::verifying_key_to_base64(&f_vk);
        let (_, vk0) = crypto::generate_signing_keypair().unwrap();
        let vk0_b64 = crypto::verifying_key_to_base64(&vk0);

        // Shared base log: founder admin + a member + a rotation (the aligned data key).
        let g = add_op("age-f", &f_id, TeamRole::Admin, vec![], &f_sk);
        let add_m = add_op(
            "age-m",
            "id-m",
            TeamRole::Member,
            control::fold::heads(std::slice::from_ref(&g)),
            &f_sk,
        );
        let rot0 = op(
            ControlOpKind::RotateDataKey {
                new_team_vk: vk0_b64.clone(),
            },
            control::fold::heads(&[g.clone(), add_m.clone()]),
            &f_sk,
        );
        let base_log = vec![g, add_m, rot0];

        // Local carries an extra RemoveMember the remote never saw.
        let rm_m = op(
            ControlOpKind::RemoveMember {
                public_key: "age-m".to_string(),
            },
            control::fold::heads(&base_log),
            &f_sk,
        );
        let mut local_log = base_log.clone();
        local_log.push(rm_m);

        // Data plane: remote is a strict descendant of local → RemoteNewer.
        let base_payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: vec![],
            rotation_generation: 0,
        };
        let local_snap = crdt::snapshot_from_payload(&base_payload).unwrap();
        let mut newer = crdt::hydrate(&local_snap).unwrap();
        newer.name = "newer".to_string();
        let remote_snap = crdt::apply_onto(&local_snap, &newer).unwrap();

        // Not covered: remote lacks our RemoveMember → converge, preserve the removal.
        let local = view(local_log, local_snap.clone(), false, Some(&vk0_b64));
        let remote = view(base_log.clone(), remote_snap.clone(), false, Some(&vk0_b64));
        assert_eq!(
            fork_authority(&local, &remote),
            ForkAuthority::Aligned,
            "same data key on both sides"
        );
        assert!(!remote_log_covers(&local, &remote));
        assert_eq!(
            decide_reconcile("t", &local, &remote).unwrap(),
            ReconcileAction::ConvergeOntoRemote,
            "a newer remote that would drop our removal must converge, not adopt"
        );

        // Covered: local's log is a subset of the remote's → verbatim adoption is safe.
        let covered_local = view(base_log.clone(), local_snap, false, Some(&vk0_b64));
        let covering_remote = view(base_log, remote_snap, false, Some(&vk0_b64));
        assert!(remote_log_covers(&covered_local, &covering_remote));
        assert_eq!(
            decide_reconcile("t", &covered_local, &covering_remote).unwrap(),
            ReconcileAction::AdoptRemote
        );
    }

    /// #11 — a REALISTIC `Unresolved` (not the synthetic junk-key state): two peers each
    /// hold a self-consistent branch whose data-key rotation the OTHER branch's
    /// concurrent removal strikes, so the union folds back to the shared base key that
    /// NEITHER blob signs with. The fail-closed arm keeps ours and does nothing.
    #[test]
    fn decide_reconcile_fails_closed_on_a_reachable_unresolved_fork() {
        let (f_sk, f_vk) = crypto::signing_keypair_from_seed(&[1u8; 32]);
        let f_id = crypto::verifying_key_to_base64(&f_vk);
        let (a_sk, a_vk) = crypto::signing_keypair_from_seed(&[2u8; 32]);
        let a_id = crypto::verifying_key_to_base64(&a_vk);
        let (b_sk, b_vk) = crypto::signing_keypair_from_seed(&[3u8; 32]);
        let b_id = crypto::verifying_key_to_base64(&b_vk);

        // Founder F admits A and B (admins) and rotates to the shared base key vk0.
        let (_, vk0) = crypto::generate_signing_keypair().unwrap();
        let (_, vk_a) = crypto::generate_signing_keypair().unwrap();
        let (_, vk_b) = crypto::generate_signing_keypair().unwrap();
        let vk0_b64 = crypto::verifying_key_to_base64(&vk0);
        let vk_a_b64 = crypto::verifying_key_to_base64(&vk_a);
        let vk_b_b64 = crypto::verifying_key_to_base64(&vk_b);

        let g = add_op("age-f", &f_id, TeamRole::Admin, vec![], &f_sk);
        let add_a = add_op(
            "age-a",
            &a_id,
            TeamRole::Admin,
            control::fold::heads(std::slice::from_ref(&g)),
            &f_sk,
        );
        let add_b = add_op(
            "age-b",
            &b_id,
            TeamRole::Admin,
            control::fold::heads(&[g.clone(), add_a.clone()]),
            &f_sk,
        );
        let rot0 = op(
            ControlOpKind::RotateDataKey {
                new_team_vk: vk0_b64.clone(),
            },
            control::fold::heads(&[g.clone(), add_a.clone(), add_b.clone()]),
            &f_sk,
        );
        let base_log = vec![g, add_a, add_b, rot0];
        let head = control::fold::heads(&base_log);

        // Local branch: A rotates to vk_a; F concurrently removes B.
        let rot_a = op(
            ControlOpKind::RotateDataKey {
                new_team_vk: vk_a_b64.clone(),
            },
            head.clone(),
            &a_sk,
        );
        let rm_b = op(
            ControlOpKind::RemoveMember {
                public_key: "age-b".to_string(),
            },
            head.clone(),
            &f_sk,
        );
        let mut local_log = base_log.clone();
        local_log.extend([rm_b, rot_a]);
        // Local folds to vk_a (B removed, A's rotation is the latest surviving one).
        assert_eq!(
            control::fold::resolve(&local_log).state.data_key(),
            Some(vk_a_b64.as_str())
        );

        // Remote branch: B rotates to vk_b; F concurrently removes A.
        let rot_b = op(
            ControlOpKind::RotateDataKey {
                new_team_vk: vk_b_b64.clone(),
            },
            head.clone(),
            &b_sk,
        );
        let rm_a = op(
            ControlOpKind::RemoveMember {
                public_key: "age-a".to_string(),
            },
            head,
            &f_sk,
        );
        let mut remote_log = base_log.clone();
        remote_log.extend([rm_a, rot_b]);
        assert_eq!(
            control::fold::resolve(&remote_log).state.data_key(),
            Some(vk_b_b64.as_str())
        );

        // The union strikes BOTH rotations (each author removed concurrently), folding
        // to vk0 — neither branch's signing key.
        let union = control::fold::union(&local_log, &remote_log);
        assert_eq!(
            control::fold::resolve(&union).state.data_key(),
            Some(vk0_b64.as_str())
        );

        let local = view(local_log, Vec::new(), true, Some(&vk_a_b64));
        let remote = view(remote_log, Vec::new(), true, Some(&vk_b_b64));
        assert_eq!(fork_authority(&local, &remote), ForkAuthority::Unresolved);
        assert_eq!(
            decide_reconcile("t", &local, &remote).unwrap(),
            ReconcileAction::KeepQuiet,
            "an unresolved fork fails closed — keep ours, adopt/re-push nothing"
        );
    }

    /// #12 — convergence/termination: once two admins have each signed a merge of the
    /// same concurrent divergence, the two merged views are same-authority (Aligned)
    /// and the pair reaches a fixed point — `decide_reconcile` of a merged view against
    /// itself is `KeepQuiet`, so there is no perpetual re-push (live-lock) between them.
    #[test]
    fn decide_reconcile_reaches_a_fixed_point_after_a_merge() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
        let (id_sk, id_vk) = crypto::signing_keypair_from_seed(&[7u8; 32]);
        let id_b64 = crypto::verifying_key_to_base64(&id_vk);
        let mut admin = member(&admin_pk);
        admin.role = TeamRole::Admin;
        admin.signing_identity = id_b64.clone();

        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);
        let genesis = ControlOp::signed(
            ControlOpKind::AddMember {
                public_key: admin_pk.clone(),
                signing_identity: id_b64,
                role: TeamRole::Admin,
            },
            vec![],
            &id_sk,
        );
        let rot0 = op(
            ControlOpKind::RotateDataKey {
                new_team_vk: vk_b64.clone(),
            },
            control::fold::heads(std::slice::from_ref(&genesis)),
            &id_sk,
        );
        let control_log = vec![genesis.clone(), rot0];
        let anchor = genesis.id().to_hex();

        // Two concurrent data-plane edits off a shared base (mergeable).
        let base_payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: vec![admin],
            rotation_generation: 0,
        };
        let base = crdt::snapshot_from_payload(&base_payload).unwrap();
        let mut lp = crdt::hydrate(&base).unwrap();
        lp.name = "L".to_string();
        let local_snap = crdt::apply_onto(&base, &lp).unwrap();
        let mut rp = crdt::hydrate(&base).unwrap();
        rp.description = Some("R".to_string());
        let remote_snap = crdt::apply_onto(&base, &rp).unwrap();

        let mk = |payload: TeamPayload, snap: Vec<u8>| DecryptedTeam {
            payload,
            snapshot: snap,
            is_admin: true,
            is_member: true,
            version: 5,
            team_verifying_key: vk_b64.clone(),
            team_signing_key: Some({
                use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
                BASE64.encode(signing_key.to_bytes())
            }),
            control_log: control_log.clone(),
        };
        let local = mk(lp, local_snap);
        let remote = mk(rp, remote_snap);

        // Both admins merge the SAME divergence (order-swapped). Both merged blobs carry
        // the same authority and converge — never a perpetual RemoteStale re-push.
        let (merged_lr, _) = build_merged_blob(&local, &remote).unwrap().unwrap();
        let (merged_rl, _) = build_merged_blob(&remote, &local).unwrap().unwrap();
        let view_lr = envelope::decrypt_team_blob(&merged_lr, &admin_secret, &anchor).unwrap();
        let view_rl = envelope::decrypt_team_blob(&merged_rl, &admin_secret, &anchor).unwrap();

        assert_eq!(
            fork_authority(&view_lr, &view_rl),
            ForkAuthority::Aligned,
            "the two independently-signed merges share one authority"
        );
        // A merged view against itself is a fixed point — no re-push, no oscillation.
        assert_eq!(
            decide_reconcile("t", &view_lr, &view_lr).unwrap(),
            ReconcileAction::KeepQuiet
        );
    }

    /// A history founded by an admin with two plain members under one data key, which the
    /// unmergeable reconciliation tests extend on each branch and seal as that admin.
    struct Divergence {
        admin_secret: String,
        admin: TeamMember,
        first_pk: String,
        second_pk: String,
        founder_sk: ed25519_dalek::SigningKey,
        signing_key: ed25519_dalek::SigningKey,
        base: Vec<ControlOp>,
        anchor: String,
    }

    impl Divergence {
        fn new() -> Self {
            let admin_secret = crypto::test_helpers::generate_secret_key();
            let (founder_sk, founder_vk) = crypto::generate_signing_keypair().unwrap();
            let admin = TeamMember {
                public_key: crypto::test_helpers::get_public_key(&admin_secret),
                name: "admin".to_string(),
                role: TeamRole::Admin,
                added_at: "2025-01-01T00:00:00Z".to_string(),
                signing_identity: crypto::verifying_key_to_base64(&founder_vk),
            };
            let first_pk =
                crypto::test_helpers::get_public_key(&crypto::test_helpers::generate_secret_key());
            let second_pk =
                crypto::test_helpers::get_public_key(&crypto::test_helpers::generate_secret_key());
            let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
            let mut base = vec![add_op(
                &admin.public_key,
                &admin.signing_identity,
                TeamRole::Admin,
                vec![],
                &founder_sk,
            )];
            for pk in [&first_pk, &second_pk] {
                let parents = vec![base.last().unwrap().id()];
                base.push(add_op(
                    pk,
                    &format!("id-{pk}"),
                    TeamRole::Member,
                    parents,
                    &founder_sk,
                ));
            }
            let parents = vec![base.last().unwrap().id()];
            base.push(op(
                ControlOpKind::RotateDataKey {
                    new_team_vk: crypto::verifying_key_to_base64(&verifying_key),
                },
                parents,
                &founder_sk,
            ));
            let anchor = control::test_support::genesis_hash(&base);
            Self {
                admin_secret,
                admin,
                first_pk,
                second_pk,
                founder_sk,
                signing_key,
                base,
                anchor,
            }
        }

        /// The shared history followed by `kind`, as one branch writes it.
        fn log(&self, kind: ControlOpKind) -> Vec<ControlOp> {
            let mut log = self.base.clone();
            let parents = vec![log.last().unwrap().id()];
            log.push(op(kind, parents, &self.founder_sk));
            log
        }

        /// A branch sealed under `log` that lists the admin and the plain members of
        /// `member_pks` at `generation`, with `incidents`, as the admin decrypts it.
        fn branch(
            &self,
            log: &[ControlOp],
            member_pks: &[&str],
            generation: u64,
            incidents: Vec<crate::domain::servers::deployment::secrets::SecretIncident>,
        ) -> DecryptedTeam {
            let mut members = vec![self.admin.clone()];
            members.extend(member_pks.iter().map(|pk| member(pk)));
            let payload = TeamPayload {
                deployment_sites: vec![],
                site_secret_emissions: vec![],
                site_secret_incidents: incidents,
                retired_integrations: Vec::new(),
                name: "T".to_string(),
                description: None,
                topic_id: None,
                integrations: vec![],
                servers: vec![],
                members,
                rotation_generation: generation,
            };
            let snapshot = crdt::snapshot_from_payload(&payload).unwrap();
            let blob = envelope::create_team_blob(
                &payload.members,
                &snapshot,
                &auth(&self.signing_key, log, 1),
            )
            .unwrap();
            self.decrypt(&blob)
        }

        fn decrypt(&self, blob: &str) -> DecryptedTeam {
            envelope::decrypt_team_blob(blob, &self.admin_secret, &self.anchor).unwrap()
        }

        fn promotion(&self) -> ControlOpKind {
            ControlOpKind::ChangeRole {
                public_key: self.first_pk.clone(),
                role: TeamRole::Admin,
            }
        }

        fn role_of_first(&self, team: &DecryptedTeam) -> TeamRole {
            team.payload
                .members
                .iter()
                .find(|m| m.public_key == self.first_pk)
                .unwrap()
                .role
        }
    }

    /// A loser holding a removal the winner lacks, and no site-secret record, still
    /// re-signs the winner's snapshot: adopting the winner verbatim would drop the
    /// removal, which the winner then recovers only if it fetches the loser's own blob.
    #[test]
    fn loser_blob_carries_a_removal_the_winner_lacks_without_any_record() {
        let fx = Divergence::new();
        let removal = |public_key: &str| ControlOpKind::RemoveMember {
            public_key: public_key.to_string(),
        };
        let winner = fx.branch(&fx.log(removal(&fx.first_pk)), &[&fx.second_pk], 1, vec![]);
        let loser = fx.branch(&fx.log(removal(&fx.second_pk)), &[&fx.first_pk], 1, vec![]);

        let (blob, _) = build_loser_blob(&loser, &winner)
            .unwrap()
            .expect("the loser holds a removal the winner lacks");
        let carried = fx.decrypt(&blob);
        assert!(
            carried
                .payload
                .members
                .iter()
                .all(|m| m.public_key != fx.first_pk && m.public_key != fx.second_pk),
            "each branch's removal revokes its member"
        );
        assert_eq!(
            carried.payload.rotation_generation, 2,
            "the removal only the loser carried advances the generation"
        );
        assert!(
            build_loser_blob(&winner, &carried).unwrap().is_none(),
            "a loser whose removals the winner reflects adopts it verbatim"
        );
    }

    /// A loser whose log promotes a member the winner still lists as a plain member
    /// re-signs the winner's snapshot with that role, and revokes no one.
    #[test]
    fn loser_blob_carries_a_role_the_winner_lacks() {
        let fx = Divergence::new();
        let members = [fx.first_pk.as_str(), fx.second_pk.as_str()];
        let winner = fx.branch(&fx.base, &members, 0, vec![]);
        let loser = fx.branch(&fx.log(fx.promotion()), &members, 0, vec![]);

        let (blob, _) = build_loser_blob(&loser, &winner)
            .unwrap()
            .expect("the loser's log sets a role the winner lacks");
        let carried = fx.decrypt(&blob);
        assert_eq!(fx.role_of_first(&carried), TeamRole::Admin);
        assert_eq!(carried.payload.rotation_generation, 0);
    }

    /// A winner whose member list contradicts a role the loser's log sets re-signs its
    /// own snapshot with that role, instead of keeping and re-pushing a blob that the
    /// unioned control plane contradicts.
    #[test]
    fn winner_blob_carries_a_role_only_the_loser_holds() {
        let fx = Divergence::new();
        let members = [fx.first_pk.as_str(), fx.second_pk.as_str()];
        let winner = fx.branch(&fx.base, &members, 0, vec![]);
        let loser = fx.branch(&fx.log(fx.promotion()), &members, 0, vec![]);

        let (blob, _) = build_winner_blob(&winner, &loser)
            .unwrap()
            .expect("the loser's log sets a role the winner lacks");
        let reconciled = fx.decrypt(&blob);
        assert_eq!(fx.role_of_first(&reconciled), TeamRole::Admin);
        assert_eq!(reconciled.payload.rotation_generation, 0);
    }
}
