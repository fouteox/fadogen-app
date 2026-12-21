use super::{HandlerCtx, events, typed_events};

/// The recovery grace window (days): a soft-evicted team is retained, blob AND gossip
/// subscription, this long before it is hard-purged, so an eclipse-forged eviction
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
/// genuine removal (§2, inherent). A hard delete here made that forgery a PERMANENT
/// partition: the victim dropped its blob and unsubscribed, so the survivor's
/// legitimate branch (which strikes the forged removal via remove-wins, its author
/// being the removed admin) could never reach it again. Instead we keep the blob (it
/// still lists us, we never adopted the tombstone) and the subscription, and only mark
/// the team evicted; recovery clears the mark ([`persist_and_emit`]), and a genuine
/// eviction that never recovers is hard-purged once the grace window elapses.
pub(super) async fn handle_eviction(
    ctx: &HandlerCtx<'_>,
) -> crate::domain::teams::error::Result<()> {
    let now = crate::infra::now_rfc3339();
    // An eviction that cannot be recorded fails the reconciliation, which fetches the
    // tombstone again.
    ctx.team_repo.mark_evicted(ctx.team_id, &now).await?;
    log::info!(
        "[Sync] Soft-evicted from team {}, retaining blob + subscription for the \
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
/// subscription. Best-effort, a failure is logged and retried on the next sweep (this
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
        log::info!("[Sync] Purged team {}, eviction grace window elapsed", id);
    }
}
