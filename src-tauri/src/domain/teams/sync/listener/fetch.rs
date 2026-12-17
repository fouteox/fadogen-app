use super::reconcile::{Reconciled, reconcile_locked};
use super::{
    AbortHandle, Arc, Endpoint, EndpointId, Fetch, FetchGate, FetchQueue, HandlerCtx, HashMap,
    HashSet, Identity, Instant, JoinError, JoinSet, Kind, Offer, Origin, Outcome, ReceivedBlob,
    Seen, SigningKey, SyncMessage, TeamError, Ticket, blob_transfer, push_current_blob,
};

/// What a fetch running beside the event loop returns: the fetch, and the blob it got.
pub(super) type Fetched = (Fetch, crate::domain::teams::error::Result<String>);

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
pub(super) struct Fetcher {
    pub(super) queue: FetchQueue,
    pub(super) running: JoinSet<Fetched>,
    /// How to abort each running fetch.
    handles: HashMap<Ticket, AbortHandle>,
    members: StoredMembers,
}

impl Fetcher {
    /// Takes an announcement into its lane, reading nothing but the local database: fetches
    /// run beside the event loop, so an announcer whose provider stalls holds up its own
    /// lane alone.
    pub(super) async fn offer(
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
            .filter(|size| super::super::protocol::peers_fetch(*size))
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
    pub(super) async fn start(&mut self, ctx: &HandlerCtx<'_>) {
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
    pub(super) async fn complete(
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
