use super::*;

/// Seniority rank of each signing identity: the founder has rank 1 and a member
/// admitted by a rank-`i` admin has rank `i + 1`, pinned by their EARLIEST valid
/// admission, a later re-add does not reset it (Keyhive's earliest-add rule; the
/// rank scheme is Kleppmann's, PaPoC'25). Ranks order conflicting removals in
/// [`remove_wins_next_strike`] because they are the one thing an attacker cannot grind:
/// an op's content hash is freely re-mintable (and the tombstone even hands a removed
/// admin the legitimate removal's hash to grind against), but nobody can lower their
/// own admission depth.
fn seniority_ranks(
    order: &[OpHash],
    known: &BTreeMap<OpHash, &ControlOp>,
    valid: &BTreeSet<OpHash>,
) -> BTreeMap<String, u64> {
    let mut ranks: BTreeMap<String, u64> = BTreeMap::new();
    for id in order {
        if !valid.contains(id) {
            continue;
        }
        let op = known[id];
        let ControlOpKind::AddMember {
            signing_identity, ..
        } = &op.kind
        else {
            continue;
        };
        let rank = if op.parents.is_empty() {
            1
        } else {
            // A valid non-genesis op's author is an admin in its causal context, so
            // their own admission was folded earlier in `order` and has a rank.
            ranks
                .get(&op.author)
                .copied()
                .map_or(u64::MAX, |r| r.saturating_add(1))
        };
        ranks.entry(signing_identity.clone()).or_insert(rank);
    }
    ranks
}

/// The next §5.3 remove-wins strike to settle: the most senior valid removal that
/// still dominates a fork, together with the ops it strikes, every valid op authored
/// by the removed member's signing identity that is CONCURRENT with the removal (the
/// removal is not in its ancestry, the author had not seen their own removal, nor it
/// in the removal's). Causally-later ops are untouched (a re-added member's ops stand,
/// the §9 anti-replay complement), and causally-earlier ones were legitimately
/// authored. Returns the highest-priority removal with a non-empty strike set so the
/// caller settles it and re-evaluates before the next removal is considered; `None`
/// when no further removal strikes anything.
///
/// Removals are ordered by the AUTHOR'S SENIORITY ([`seniority_ranks`]), then, for
/// equal-rank authors, where seniority cannot decide, by the author's signing
/// IDENTITY, and finally op id. The identity tiebreak is the key: two admins admitted
/// by the same sponsor share a rank, so a hash-first tiebreak between their mutual
/// removals is grindable (an attacker mints op ids until theirs sorts first). The
/// author identity is fixed at join, BEFORE any conflict exists, so it cannot be
/// ground at removal time. Documented residual: an admin senior to every survivor can
/// contest their own removal with a forged concurrent counter-removal, and an attacker
/// may still grind their identity at join, inherent to any coordination-free
/// deterministic tiebreak (ERA 2026; Keyhive accepts the same).
///
/// `settled` is the set of removals already settled effective this fold: they are
/// IMMUNE, never returned as victims, so a junior removal cannot strike back a senior
/// one that already dominated. This is what makes a frustrated removal cycle resolve
/// coherently (see [`resolve`] step 5).
pub(super) fn remove_wins_next_strike(
    order: &[OpHash],
    known: &BTreeMap<OpHash, &ControlOp>,
    ancestry: &BTreeMap<OpHash, BTreeSet<OpHash>>,
    valid: &BTreeSet<OpHash>,
    settled: &BTreeSet<OpHash>,
) -> Option<(OpHash, Vec<OpHash>)> {
    let ranks = seniority_ranks(order, known, valid);
    let mut removals: Vec<OpHash> = order
        .iter()
        .filter(|id| {
            valid.contains(*id) && matches!(known[*id].kind, ControlOpKind::RemoveMember { .. })
        })
        .copied()
        .collect();
    removals.sort_by(|a, b| {
        let rank = |id: &OpHash| ranks.get(&known[id].author).copied().unwrap_or(u64::MAX);
        rank(a)
            .cmp(&rank(b))
            .then_with(|| known[a].author.cmp(&known[b].author))
            .then_with(|| a.cmp(b))
    });

    for removal_id in &removals {
        // A removal already settled effective has done its striking; don't reconsider
        // it (and never let it be a victim below, it is immune).
        if settled.contains(removal_id) {
            continue;
        }
        let ControlOpKind::RemoveMember { public_key } = &known[removal_id].kind else {
            continue;
        };
        // The identity the removal revokes: the removed member's pinned signing
        // identity in the removal's own causal context.
        let context = authorization::context_state(order, known, valid, &ancestry[removal_id]);
        let Some(removed) = context.member(public_key) else {
            continue;
        };

        let victims: Vec<OpHash> = order
            .iter()
            .filter(|op_id| {
                **op_id != *removal_id
                    && valid.contains(*op_id)
                    && !settled.contains(*op_id)
                    && known[*op_id].author == removed.signing_identity
                    && !ancestry[*op_id].contains(removal_id)
                    && !ancestry[removal_id].contains(op_id)
            })
            .copied()
            .collect();
        if !victims.is_empty() {
            return Some((*removal_id, victims));
        }
    }
    None
}
