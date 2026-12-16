use super::{Causality, control, crdt, envelope};

/// What [`reconcile_locked`] should do with an authenticated remote frame, once the
/// pure decision has been made, separated from the I/O so the decision logic is
/// unit-testable end to end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReconcileAction {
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
/// SECURITY: the control-plane fork-authority gate (§5.3/§7, defect #4's C1/C3) is
/// decided BEFORE the data-plane `crdt::compare`, on the fold of the UNION of the two
/// control logs. A forged or stale branch can carry an arbitrarily newer version
/// vector, so a frame whose authority lost the fork must never reach the CRDT
/// comparison. Extracting this composition (not just the individual predicates) is
/// what lets a test pin the ordering: reorder the two and an eclipsed victim never
/// recovers.
pub(super) fn decide_reconcile(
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
            // §7 recovery: our branch lost the fork, an eclipsed peer receiving the
            // survivor's branch, or a peer that missed a rotation.
            return Ok(ReconcileAction::ConvergeOntoRemote);
        }
        ForkAuthority::Aligned => {}
    }

    // The CRDT version vectors decide, the u64 version no longer gates merges.
    Ok(match crdt::compare(&local.snapshot, &remote.snapshot)? {
        // Identical histories: keep ours, nothing to converge.
        Causality::Equal => ReconcileAction::KeepQuiet,
        // We already hold every remote op: keep ours, nudge the stale peer.
        Causality::RemoteContained => ReconcileAction::KeepAndRepush,
        // Remote dominates the data plane. When its log also carries every local
        // control op, adopt it verbatim; otherwise converge without dropping ours
        // (union + re-sign when we hold the key, the P2.1a adopt-verbatim gap).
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
pub(super) enum RemoteFrame {
    /// Unauthenticated or self-inconsistent: drop without any side effect.
    Ignore,
    /// Authenticated, but announced under another version than the one it signs, which it
    /// carries: drop, since only an announcement under that version may be reconciled.
    Misversioned(u64),
    /// Authenticated, but the frame's own fold no longer lists us. Carries the
    /// decrypted blob so the caller can run the §9 anti-replay guard (re-fold against
    /// our local log) before actually evicting.
    SelfAbsent(Box<envelope::DecryptedTeam>),
    /// Authenticated and version-consistent, proceed with apply/merge.
    Accept(Box<envelope::DecryptedTeam>),
}

/// Classifies a received frame from its decryption outcome.
///
/// `decrypt_team_blob` has already enforced the genesis anchor and the payload
/// signature, so an `Err` is unauthenticated (forged, re-rooted, or simply not
/// addressed to us) and is ignored, a remote peer can never trigger local deletion
/// with an unauthenticated message. `SelfAbsent` is returned when the authenticated
/// blob's control-plane fold no longer lists our age public key; whether that is a
/// genuine eviction or a replayed stale removal is decided by the caller against our
/// local log (the eviction is destructive, so it must not act on one frame alone).
pub(super) fn classify_remote_frame(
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
/// against the union's establishes which branch, if any, lost the fork: a removed
/// admin's forged branch folds to a superseded key once the survivor's removal is in
/// view, however new its version vector claims to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ForkAuthority {
    /// Both sides sign with the data key the union folds to, same authority branch;
    /// the data-plane CRDT decides.
    Aligned,
    /// The remote's data key lost the fork (a stale peer, or a removed admin's
    /// forgery): never adopt; re-push ours so the stale peer recovers.
    RemoteStale,
    /// OUR data key lost the fork while the remote's holds it, we are the eclipsed
    /// or stale side: converge onto the remote branch (§7 recovery).
    LocalSuperseded,
    /// Neither side signs with the union's data key (or the union folds to none):
    /// fail closed, keep ours, wait for a peer holding the authoritative branch.
    Unresolved,
}

/// Classifies the fork between two authenticated views (see [`ForkAuthority`]).
pub(super) fn fork_authority(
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

/// Whether the remote log already carries every local control op (by id), the case
/// where a verbatim adoption drops nothing from the control plane.
pub(super) fn remote_log_covers(
    local: &envelope::DecryptedTeam,
    remote: &envelope::DecryptedTeam,
) -> bool {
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

/// §9 anti-replay eviction guard (pure). The remote frame's fold no longer lists
/// `self_pk`; decide whether that is a GENUINE eviction by re-folding the UNION of our
/// local and the remote control logs. A replayed stale `RemoveMember` is out-voted by a
/// causally-later `AddMember` in the local log (so a re-added member is not re-evicted),
/// while a genuine removal we have not yet applied still resolves to absent. With no
/// local log there is nothing to merge, the frame stands on its own.
pub(super) fn evicted_after_union(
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
