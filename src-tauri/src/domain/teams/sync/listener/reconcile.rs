use super::apply::{adopt_remote, apply_admin_merge, converge_onto_remote};
use super::decision::{
    ReconcileAction, RemoteFrame, classify_remote_frame, decide_reconcile, evicted_after_union,
};
use super::eviction::handle_eviction;
use super::{AuditRecord, HandlerCtx, Identity, ReceivedBlob, control, crypto, envelope};

/// What reconciling a fetched blob did.
pub(super) struct Reconciled {
    /// Whether to announce our current blob again, once the lock is released.
    pub(super) repush: bool,
    /// Whether the fetched blob authenticated under the version its announcement names. A
    /// genuine blob announced under another version does not, and sets `misversioned`.
    pub(super) authenticated: bool,
    /// Whether the fetched blob, once authenticated, lists its announcer as a member.
    pub(super) vouched: bool,
    /// The version the fetched blob signs, when it authenticated but its announcement named
    /// another one.
    pub(super) misversioned: Option<u64>,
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
pub(super) async fn reconcile_locked(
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
                     in the unioned control log, replayed/stale)",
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
    // function so the COMPOSITION, the gate runs BEFORE `crdt::compare`, is testable;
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
            // and rebroadcast it, the convergence driver. Returns whether to re-push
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

/// Emits the control-plane attribution trail (§C4, phase P3) for a remote frame that
/// changes our authority: an info line per applied op with the identity that authored
/// it and the resolved membership summary, plus a WARN line per op the union fold
/// rejected, a forged or superseded op that lost the §5.3 fork, the security-relevant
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
