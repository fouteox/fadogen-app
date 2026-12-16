use super::{
    AnnouncementSequence, Announcer, Arc, BlobVersions, CancellationToken, Duration, EndpointId,
    GossipSender, HandlerCtx, Notify, PublishedBlobs, SigningKey, TeamError, crypto, envelope,
};

/// Re-announces the current local blob so that stale peers converge, under the version
/// that very blob signs, since peers discard a blob announced under another version. The
/// version recorded for its digest serves when there is one. Otherwise the version is read
/// from the blob once it authenticates, so that a blob no announcement recorded, such as
/// one persisted while its announcement failed or before sync started, still reaches peers.
pub(super) async fn push_current_blob(ctx: &HandlerCtx<'_>) {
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
    super::super::sleep_jitter().await;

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
pub(super) struct TombstoneRounds {
    pub(super) team_id: String,
    pub(super) sender: GossipSender,
    pub(super) published: PublishedBlobs,
    pub(super) provider: EndpointId,
    pub(super) signer: SigningKey,
    pub(super) sequence: Arc<AnnouncementSequence>,
    pub(super) versions: BlobVersions,
}

impl TombstoneRounds {
    /// Runs a round each time `requests` asks for one, one round at a time and at least
    /// [`ROUND_SPACING`] after the previous one, until `stop` fires. Requests made meanwhile
    /// leave a single pending one, so that neighbor churn starts rounds that far apart only.
    pub(super) async fn run(self, requests: Arc<Notify>, stop: CancellationToken) {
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
