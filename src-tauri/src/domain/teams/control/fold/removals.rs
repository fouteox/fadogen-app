use super::*;

/// A valid op that ends a membership or an admin role, as judged in its causal context.
pub(super) struct Revocation {
    pub(super) id: OpHash,
    pub(super) author: String,
    /// Seniority rank of the author ([`ControlState::rank`]).
    pub(super) author_rank: u64,
    /// Every signing identity the targeted key was admitted under.
    pub(super) revoked: BTreeSet<String>,
}

impl Revocation {
    /// Settlement order: the most senior author first, and among one author's own a
    /// departure before the rest, so that an admin who left decides nothing more. The
    /// author's identity then the op id only make the order total: equals cannot revoke
    /// one another, so nothing is won by sorting first among them.
    fn priority(&self) -> (u64, &str, bool, OpHash) {
        let revokes_another = !self.revoked.contains(&self.author);
        (self.author_rank, &self.author, revokes_another, self.id)
    }
}

/// The next remove-wins strike to settle (ADR 0007): the most senior valid revocation
/// that still dominates a fork, together with the ops it strikes, every valid op
/// authored by an identity it revokes that is CONCURRENT with it (the revocation is not
/// in the op's ancestry, the author had not seen it, nor the op in the revocation's).
/// Causally-later ops are untouched (a re-added member's ops stand, the anti-replay
/// complement), and causally-earlier ones were legitimately authored. Returns the
/// highest-priority revocation with a non-empty strike set so the caller settles it and
/// re-evaluates before the next one is considered; `None` when none strikes anything.
///
/// Settling by seniority is what makes a revocation final: an admin can only be revoked
/// by someone strictly senior, whose revocation settles before any op of the revoked
/// admin gets to strike. Seniority cannot be ground: an op's content hash is freely
/// re-mintable, but nobody can lower their own admission depth.
///
/// `settled` is the set of revocations already settled effective this fold: they are
/// IMMUNE, never returned as victims. They still strike, since striking an op can make
/// one of its descendants valid: that of an admin whose own departure was struck.
pub(super) fn remove_wins_next_strike(
    order: &[OpHash],
    known: &BTreeMap<OpHash, &ControlOp>,
    ancestry: &BTreeMap<OpHash, BTreeSet<OpHash>>,
    pass: &authorization::CausalPass,
    settled: &BTreeSet<OpHash>,
) -> Option<(OpHash, Vec<OpHash>)> {
    let mut revocations: Vec<&Revocation> = pass.revocations.iter().collect();
    revocations.sort_by(|a, b| a.priority().cmp(&b.priority()));

    revocations.into_iter().find_map(|revocation| {
        let victims: Vec<OpHash> = order
            .iter()
            .filter(|op_id| {
                **op_id != revocation.id
                    && pass.valid.contains(*op_id)
                    && !settled.contains(*op_id)
                    && revocation.revoked.contains(&known[*op_id].author)
                    && !ancestry[*op_id].contains(&revocation.id)
                    && !ancestry[&revocation.id].contains(op_id)
            })
            .copied()
            .collect();
        (!victims.is_empty()).then_some((revocation.id, victims))
    })
}
