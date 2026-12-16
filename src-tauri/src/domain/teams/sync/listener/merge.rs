use super::{TeamError, TeamMember, TeamService, control, crdt, crypto, envelope};

/// Aligns the data-plane member list with the folded control plane, the authority.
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

/// The signing key a re-signed merge must use: the secret for the data key the unioned
/// control log folds to (`merged_data_key`), held by whichever side established it.
///
/// Because the merged blob carries that same unioned log, signing with this key makes
/// the blob self-consistent BY CONSTRUCTION, every peer folds the same log to the same
/// data key and verifies the signature against it (this is what lets concurrent dual
/// rotations converge instead of bricking, and removes the P2.3a parity-disagreement
/// hazard). Errors if we hold neither side's matching key (we then drop the frame rather
/// than sign an unverifiable blob); the merge is re-driven once we receive the key.
pub(super) fn merge_signing_material<'a>(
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

/// Builds the signed, merged team blob from two divergent decrypted views, the
/// pure (no-I/O) core of [`apply_admin_merge`], so the merge logic is unit-testable.
///
/// Steps: CRDT union of the two snapshots → open-window rotation reconciliation → fold
/// the reconciled payload back into the snapshot → union the control logs → sign with
/// the data key that union folds to. The reconcile runs here on purpose: a concurrent
/// merge is exactly where a credential created concurrently with a removal reappears (a
/// member removed on one device, a server/integration added on another), and the
/// merging admin is the one positioned to rotate it, see
/// [`TeamService::regenerate_exposed_unprovisioned_servers`]. Signing with the unioned
/// log's folded data key makes the merged blob decrypt for every peer (including under
/// a concurrent dual rotation); `None` when a shallow-history gap makes a lossless merge
/// impossible. Returns `(blob, version)`.
pub(super) fn build_merged_blob(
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

/// The folded authority of the UNION of two divergent control logs, the single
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
/// log folds to (held by whichever side established it, [`merge_signing_material`]).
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
/// Order: higher **rotation generation** first (more removals, keep the larger
/// revocation state), then the higher signed **version**, then a content **hash**
/// as a final symmetric tiebreak. Returns whether the REMOTE should win.
pub(super) fn unmergeable_winner_is_remote(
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
pub(super) fn build_winner_blob(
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
pub(super) fn build_loser_blob(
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
