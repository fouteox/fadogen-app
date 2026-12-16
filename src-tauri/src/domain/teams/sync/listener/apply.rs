use super::merge::{
    build_loser_blob, build_merged_blob, build_winner_blob, merge_signing_material,
    unmergeable_winner_is_remote,
};
use super::{HandlerCtx, control, crypto, envelope, events, typed_events};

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
    // eclipse-forged tombstone, the survivor's branch has now reinstated us, clear the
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
pub(super) async fn adopt_remote(
    ctx: &HandlerCtx<'_>,
    blob: &str,
    decrypted: &envelope::DecryptedTeam,
) -> crate::domain::teams::error::Result<()> {
    persist_and_emit(ctx, blob, decrypted.version).await
}

/// Converges onto the remote's authority branch (§7 recovery, and the log-preserving
/// replacement of a plain adoption). When we hold the signing key for the data key
/// the UNIONED control log folds to, we merge: the signed result carries the union
/// of both logs and our concurrent data edits, and re-broadcasts, healing the whole
/// topic. Otherwise we adopt the authenticated remote verbatim: its log carries the
/// authoritative branch (including any removal that invalidated ours), so from then
/// on [`fork_authority`] rejects every replay or extension of the losing branch,
/// the property that makes an eclipse capture transient (#4 C1).
pub(super) async fn converge_onto_remote(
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
/// concurrent rotation, and a rotation on member removal is what revokes a removed
/// admin, so reverting it would let them regain trust.
pub(super) async fn apply_admin_merge(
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
/// peers converge. A non-blocking send with no jitter, safe under the blob lock, and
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
