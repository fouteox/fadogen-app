//! Deterministic fold of the control-plane op-DAG into resolved team authority.
//!
//! `resolve` verifies every op, drops ops whose ancestry is incomplete (buffered as
//! `pending`), then resolves the DAG under the authorization policy of
//! ADR 0006/0007:
//!
//! 1. **Causal authorization** — every op is judged against the state folded
//!    from its OWN ancestry (the causal context its author saw), not a global
//!    linearization: the author must be an admin there, and removals/demotions must
//!    not strip the last admin. The genesis (the unique parentless founder self-add
//!    as admin; smallest id if a forged log carries several) self-authorizes.
//! 2. **Remove-wins (ADR 0007)** — an op authored by a member whose `RemoveMember` is
//!    CONCURRENT with it (neither in the other's ancestry) is struck: the removal
//!    dominates the fork. Striking cascades by re-evaluation (ops by members admitted
//!    through a struck op lose their authorization). Conflicting sibling removals
//!    (mutual removal) resolve to the MORE SENIOR author's ([`seniority_ranks`]):
//!    deterministic, symmetric, and not grindable — every peer picks the same winner.
//! 3. **Application** — the surviving ops are left-folded in one deterministic
//!    topological order (parents first, ties by id); a last-admin guard re-checked at
//!    application time keeps concurrent removals from folding to a zero-admin state.
//!
//! **Authoritative resolution.** This fold is the SOLE source of team authority,
//! consumed by `decrypt_team_blob` (data key + roles + membership) and the listener
//! (eviction, merge signing key, and the fork-authority gate that makes an eclipse
//! transient — defect #4's C1). The result is permutation-invariant and fail-closed:
//! it depends only on the SET of ops.

use std::collections::{BTreeMap, BTreeSet};

use super::op::{ControlOp, ControlOpKind, OpHash};
use crate::domain::teams::model::TeamRole;

/// A member as resolved by the control plane: only the authority-relevant fields.
/// The data-plane `name` / `added_at` are descriptive and live in the Loro payload,
/// not here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedMember {
    pub public_key: String,
    pub signing_identity: String,
    pub role: TeamRole,
}

/// The resolved team authority: the current member set (keyed by age public key)
/// and the current data key established by the latest applied `RotateDataKey`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ControlState {
    members: BTreeMap<String, ResolvedMember>,
    data_key: Option<String>,
}

impl ControlState {
    /// The member with this age public key, if present.
    pub fn member(&self, public_key: &str) -> Option<&ResolvedMember> {
        self.members.get(public_key)
    }

    /// All resolved members, ordered by age public key.
    pub fn members(&self) -> impl Iterator<Item = &ResolvedMember> {
        self.members.values()
    }

    /// Number of members.
    pub fn member_count(&self) -> usize {
        self.members.len()
    }

    /// The current team data key (base64 Ed25519 verifying key), if any rotation
    /// has been applied.
    pub fn data_key(&self) -> Option<&str> {
        self.data_key.as_deref()
    }

    /// Whether `signing_identity` belongs to a current admin — the authority check
    /// at the heart of the policy.
    fn is_admin(&self, signing_identity: &str) -> bool {
        self.members
            .values()
            .any(|m| m.role == TeamRole::Admin && m.signing_identity == signing_identity)
    }

    fn admin_count(&self) -> usize {
        self.members
            .values()
            .filter(|m| m.role == TeamRole::Admin)
            .count()
    }

    /// Whether removing/demoting `public_key` would leave the team with no admin.
    fn would_strip_last_admin(&self, public_key: &str) -> bool {
        self.member(public_key)
            .is_some_and(|m| m.role == TeamRole::Admin)
            && self.admin_count() == 1
    }
}

/// Why a (signature-valid, parent-known) op did not take effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    /// The op's signature did not verify against its author (or was malformed).
    BadSignature,
    /// The author is not an admin in the op's causal context, or the parentless op
    /// is not a valid genesis (founder self-add as admin into an empty state).
    Unauthorized,
    /// The op would leave the team with no admin (removal/demotion of the last one).
    LastAdmin,
    /// Remove-wins (§5.3): the op is authored by a member whose removal is CONCURRENT
    /// with it (the removal is not in the op's ancestry, nor the op in the removal's),
    /// so the removal dominates and the op is invalidated.
    RemovedAuthor,
}

/// The outcome of folding a set of ops.
#[derive(Debug, Default)]
pub struct Resolution {
    /// The resolved authority.
    pub state: ControlState,
    /// Ops that took effect, in the deterministic fold order.
    pub applied: Vec<OpHash>,
    /// Ops dropped for the given reason (signature-valid but unauthorized / malformed,
    /// or signature-invalid), sorted by id.
    pub rejected: Vec<(OpHash, RejectReason)>,
    /// Ops buffered because part of their ancestry is absent from the log (a parent
    /// was never delivered), and so are their descendants — sorted by id.
    pub pending: Vec<OpHash>,
}

/// The genesis op of a log: the unique parentless op (the founder's self-signed
/// `AddMember`, the control-plane TOFU anchor). Returns `None` if there is not
/// exactly one parentless op — a malformed or forged log has zero or several, and
/// must not be anchored to. Its [`id`](ControlOp::id) is what a peer pins; its
/// `author` is the founder identity.
pub fn genesis(ops: &[ControlOp]) -> Option<&ControlOp> {
    let mut roots = ops.iter().filter(|op| op.parents.is_empty());
    let first = roots.next()?;
    match roots.next() {
        None => Some(first),
        Some(_) => None,
    }
}

/// The current heads (frontier) of the log: the ops no other op lists as a parent.
/// A newly authored op extends these, so `heads` is what the write path passes as
/// the next op's `parents`. Sorted ascending for a deterministic, canonical parent
/// set. Empty for an empty log (so the genesis op is parentless).
pub fn heads(ops: &[ControlOp]) -> Vec<OpHash> {
    let ids: BTreeSet<OpHash> = ops.iter().map(ControlOp::id).collect();
    let referenced: BTreeSet<OpHash> = ops
        .iter()
        .flat_map(|op| op.parents.iter().copied())
        .collect();
    ids.difference(&referenced).copied().collect()
}

/// Merges two control logs into one — the CRDT merge of a grow-only op set. The
/// result is the union deduplicated by content id and ordered by id, so two peers
/// merging the same pair (in either order) produce byte-identical logs. Each op is
/// [canonicalized](ControlOp::canonicalized) first so two same-id variants that
/// differ only in parent order/duplicates collapse to identical bytes. On an id
/// collision the choice is [`supersedes`]: a variant that VERIFIES always beats a
/// non-verifying one (so a same-id forged/tampered twin can never evict a valid op —
/// the id excludes the signature, making such twins trivial to craft), and among
/// equal-validity variants the lexicographically smaller signature wins (a no-op for
/// honest peers, since Ed25519 is deterministic, and merely canonical for two
/// tampered copies). Authority is then the [`resolve`] of the union.
pub fn union(a: &[ControlOp], b: &[ControlOp]) -> Vec<ControlOp> {
    let mut by_id: BTreeMap<OpHash, ControlOp> = BTreeMap::new();
    for op in a.iter().chain(b) {
        let op = op.canonicalized();
        by_id
            .entry(op.id())
            .and_modify(|existing| {
                if supersedes(&op, existing) {
                    *existing = op.clone();
                }
            })
            .or_insert(op);
    }
    by_id.into_values().collect()
}

/// Whether `candidate` should replace `current` among two same-id variants. A
/// verifying op always supersedes a non-verifying one, so a valid op survives the
/// merge whenever one exists; ties (both valid — hence byte-identical for honest
/// peers — or both invalid) break on the smaller signature for an order-independent,
/// peer-stable result.
fn supersedes(candidate: &ControlOp, current: &ControlOp) -> bool {
    match (candidate.verify(), current.verify()) {
        (true, false) => true,
        (false, true) => false,
        _ => candidate.signature < current.signature,
    }
}

/// Folds the op-DAG into the resolved team authority. Permutation-invariant: the
/// result depends only on the SET of ops, not their order in `ops`.
pub fn resolve(ops: &[ControlOp]) -> Resolution {
    let mut resolution = Resolution::default();

    // 1. Verify each op's signature + content integrity; index the valid ones by
    //    content id (deduping identical ids — the fold is idempotent). A
    //    signature-invalid op never enters the DAG.
    let mut known: BTreeMap<OpHash, &ControlOp> = BTreeMap::new();
    for op in ops {
        let id = op.id();
        if op.verify() {
            known.insert(id, op);
        } else {
            resolution.rejected.push((id, RejectReason::BadSignature));
        }
    }

    // 2. An op is resolvable iff its ENTIRE ancestry is present. One whose parent
    //    was never delivered is buffered as `pending`, and so are its descendants.
    //    Fixpoint over "all parents resolvable" (monotone → terminates).
    let mut resolvable: BTreeSet<OpHash> = BTreeSet::new();
    loop {
        let mut grew = false;
        for (id, op) in &known {
            if resolvable.contains(id) {
                continue;
            }
            if op.parents.iter().all(|p| resolvable.contains(p)) {
                resolvable.insert(*id);
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    for id in known.keys() {
        if !resolvable.contains(id) {
            resolution.pending.push(*id);
        }
    }

    // 3. Topologically order the resolvable set (parents before children), ties
    //    broken by id ascending → output independent of input order.
    let order = topo_order(&known, &resolvable);

    // 4. Transitive ancestry of each resolvable op — the causal context §5.2
    //    authorizes against and §5.3's concurrency test is defined on. Parents come
    //    before children in `order`, so each set builds on its parents'.
    let mut ancestry: BTreeMap<OpHash, BTreeSet<OpHash>> = BTreeMap::new();
    for id in &order {
        let mut anc: BTreeSet<OpHash> = BTreeSet::new();
        for parent in &known[id].parents {
            anc.insert(*parent);
            anc.extend(ancestry[parent].iter().copied());
        }
        ancestry.insert(*id, anc);
    }

    // 5. Remove-wins settlement (§5.3), ordered by seniority. Re-run the causal
    //    pass, then settle ONE removal at a time — the most senior valid removal that
    //    still has un-struck concurrent victims — striking the ops its removed member
    //    authored concurrently with it. Re-evaluating from scratch cascades the strike
    //    (an admin admitted by a struck op loses authorization on the next pass).
    //
    //    A settled removal is EFFECTIVE and IMMUNE: a later (more junior) removal can
    //    never strike it back. This is what makes the strike set coherent by
    //    construction — a frustrated cycle of mutual concurrent removals (F removes B,
    //    B removes X, X removes F) has no consistent Boolean strike fixpoint, and the
    //    old monotone accumulator resolved it into a self-contradiction (an op marked
    //    `RemovedAuthor` whose author was in fact present). Seniority breaks the cycle
    //    deterministically; immunity guarantees a struck op's author really is removed
    //    in the final state. `settled` grows by one removal per round (bounded by the
    //    removal count), so this terminates.
    let mut struck: BTreeSet<OpHash> = BTreeSet::new();
    let mut settled: BTreeSet<OpHash> = BTreeSet::new();
    let pass = loop {
        let pass = causal_pass(&order, &known, &ancestry, &struck);
        match remove_wins_next_strike(&order, &known, &ancestry, &pass.valid, &settled) {
            Some((removal, victims)) => {
                settled.insert(removal);
                struck.extend(victims);
            }
            None => break pass,
        }
    };
    resolution
        .rejected
        .extend(struck.iter().map(|id| (*id, RejectReason::RemovedAuthor)));
    resolution.rejected.extend(pass.rejected);

    // 6. Left-fold the surviving ops in the deterministic order. Authorization was
    //    causal (step 5); the only check re-evaluated against the RUNNING merged
    //    state is the last-admin guard, so ops that were each safe in their own
    //    causal context can never combine into a zero-admin team.
    for id in &order {
        if !pass.valid.contains(id) {
            continue;
        }
        let op = known[id];
        if violates_last_admin(op, &resolution.state) {
            resolution.rejected.push((*id, RejectReason::LastAdmin));
            continue;
        }
        apply(op, &mut resolution.state);
        resolution.applied.push(*id);
    }

    // A signature-invalid op shares its id with any valid same-content variant (the
    // id excludes the signature, op.rs), so a tampered duplicate of a valid op would
    // otherwise leave the same id in BOTH `applied` and `rejected`. When a valid
    // variant exists in the DAG its outcome is authoritative — drop the bad-signature
    // copy so the two sets stay disjoint, then collapse identical entries (e.g. two
    // tampered copies of the same op).
    resolution
        .rejected
        .retain(|(id, reason)| *reason != RejectReason::BadSignature || !known.contains_key(id));
    resolution.rejected.sort_by_key(|(id, _)| *id);
    resolution.rejected.dedup();
    resolution.pending.sort_unstable();
    resolution
}

/// Kahn's algorithm over the resolvable subgraph. The ready frontier is a
/// `BTreeSet`, so the smallest id is always popped next: a deterministic,
/// input-order-independent topological order. A cycle is cryptographically infeasible
/// (a parent's id is fixed before any child can reference it); were one to exist its
/// ops would never satisfy the resolvable fixpoint in [`resolve`] and would surface
/// as `pending`, never reaching this function — so every resolvable op is emitted.
fn topo_order(known: &BTreeMap<OpHash, &ControlOp>, resolvable: &BTreeSet<OpHash>) -> Vec<OpHash> {
    let mut indegree: BTreeMap<OpHash, usize> = BTreeMap::new();
    let mut children: BTreeMap<OpHash, Vec<OpHash>> = BTreeMap::new();
    for id in resolvable {
        let parents: Vec<OpHash> = known[id]
            .parents
            .iter()
            .copied()
            .filter(|p| resolvable.contains(p))
            .collect();
        indegree.insert(*id, parents.len());
        for parent in parents {
            children.entry(parent).or_default().push(*id);
        }
    }

    let mut ready: BTreeSet<OpHash> = indegree
        .iter()
        .filter(|(_, deg)| **deg == 0)
        .map(|(id, _)| *id)
        .collect();

    let mut order = Vec::with_capacity(resolvable.len());
    while let Some(id) = ready.iter().next().copied() {
        ready.remove(&id);
        order.push(id);
        if let Some(cs) = children.get(&id) {
            for child in cs {
                let deg = indegree.get_mut(child).expect("child indegree tracked");
                *deg -= 1;
                if *deg == 0 {
                    ready.insert(*child);
                }
            }
        }
    }
    order
}

/// One causal-authorization pass over the DAG (excluding the `struck` ops).
struct CausalPass {
    /// Ops authorized in their causal context, ready for application.
    valid: BTreeSet<OpHash>,
    /// Ops rejected by the §5.2 policy (unauthorized author / last-admin guard),
    /// with the reason.
    rejected: Vec<(OpHash, RejectReason)>,
}

/// Runs the §5.2 causal authorization over every non-struck op, in topo order:
/// each op is judged against the state folded from its own (valid) ancestry — the
/// team as its author saw it — so concurrent branches don't affect each other's
/// authorization. Parents precede children in `order`, so each ancestor's validity
/// is settled before it is needed.
fn causal_pass(
    order: &[OpHash],
    known: &BTreeMap<OpHash, &ControlOp>,
    ancestry: &BTreeMap<OpHash, BTreeSet<OpHash>>,
    struck: &BTreeSet<OpHash>,
) -> CausalPass {
    let genesis = winning_genesis(order, known, struck);
    let mut pass = CausalPass {
        valid: BTreeSet::new(),
        rejected: Vec::new(),
    };
    for id in order {
        if struck.contains(id) {
            continue;
        }
        let op = known[id];
        let context = context_state(order, known, &pass.valid, &ancestry[id]);
        match authorize(op, &context, genesis) {
            Ok(()) => {
                pass.valid.insert(*id);
            }
            Err(reason) => pass.rejected.push((*id, reason)),
        }
    }
    pass
}

/// The state an op is authorized against: the fold of the valid ops in its
/// ancestry, applied in the global deterministic order restricted to that ancestry.
fn context_state(
    order: &[OpHash],
    known: &BTreeMap<OpHash, &ControlOp>,
    valid: &BTreeSet<OpHash>,
    ancestors: &BTreeSet<OpHash>,
) -> ControlState {
    let mut state = ControlState::default();
    for id in order {
        if ancestors.contains(id) && valid.contains(id) {
            apply(known[id], &mut state);
        }
    }
    state
}

/// The one parentless op that self-authorizes as the genesis: the founder self-added
/// as admin. A forged log carrying several such roots resolves to the smallest id —
/// deterministic, and irrelevant in practice since `decrypt_team_blob` refuses any
/// blob whose genesis is not unique ([`genesis`]) or not the pinned anchor.
fn winning_genesis(
    order: &[OpHash],
    known: &BTreeMap<OpHash, &ControlOp>,
    struck: &BTreeSet<OpHash>,
) -> Option<OpHash> {
    order
        .iter()
        .filter(|id| !struck.contains(*id))
        .filter(|id| {
            let op = known[*id];
            op.parents.is_empty()
                && matches!(
                    &op.kind,
                    ControlOpKind::AddMember {
                        signing_identity,
                        role: TeamRole::Admin,
                        ..
                    } if *signing_identity == op.author
                )
        })
        .min()
        .copied()
}

/// Seniority rank of each signing identity: the founder has rank 1 and a member
/// admitted by a rank-`i` admin has rank `i + 1`, pinned by their EARLIEST valid
/// admission — a later re-add does not reset it (Keyhive's earliest-add rule; the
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
/// still dominates a fork, together with the ops it strikes — every valid op authored
/// by the removed member's signing identity that is CONCURRENT with the removal (the
/// removal is not in its ancestry — the author had not seen their own removal — nor it
/// in the removal's). Causally-later ops are untouched (a re-added member's ops stand,
/// the §9 anti-replay complement), and causally-earlier ones were legitimately
/// authored. Returns the highest-priority removal with a non-empty strike set so the
/// caller settles it and re-evaluates before the next removal is considered; `None`
/// when no further removal strikes anything.
///
/// Removals are ordered by the AUTHOR'S SENIORITY ([`seniority_ranks`]), then — for
/// equal-rank authors, where seniority cannot decide — by the author's signing
/// IDENTITY, and finally op id. The identity tiebreak is the key: two admins admitted
/// by the same sponsor share a rank, so a hash-first tiebreak between their mutual
/// removals is grindable (an attacker mints op ids until theirs sorts first). The
/// author identity is fixed at join, BEFORE any conflict exists, so it cannot be
/// ground at removal time. Documented residual: an admin senior to every survivor can
/// contest their own removal with a forged concurrent counter-removal, and an attacker
/// may still grind their identity at join — inherent to any coordination-free
/// deterministic tiebreak (ERA 2026; Keyhive accepts the same).
///
/// `settled` is the set of removals already settled effective this fold: they are
/// IMMUNE — never returned as victims — so a junior removal cannot strike back a senior
/// one that already dominated. This is what makes a frustrated removal cycle resolve
/// coherently (see [`resolve`] step 5).
fn remove_wins_next_strike(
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
        // it (and never let it be a victim below — it is immune).
        if settled.contains(removal_id) {
            continue;
        }
        let ControlOpKind::RemoveMember { public_key } = &known[removal_id].kind else {
            continue;
        };
        // The identity the removal revokes: the removed member's pinned signing
        // identity in the removal's own causal context.
        let context = context_state(order, known, valid, &ancestry[removal_id]);
        let Some(removed) = context.member(public_key) else {
            continue;
        };
        let removed_identity = removed.signing_identity.clone();

        let victims: Vec<OpHash> = order
            .iter()
            .filter(|op_id| {
                **op_id != *removal_id
                    && valid.contains(*op_id)
                    && !settled.contains(*op_id)
                    && known[*op_id].author == removed_identity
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

/// The authorization policy (ADR 0006), evaluated against the
/// op's causal context. `genesis` is the one parentless op allowed to self-authorize
/// ([`winning_genesis`]).
fn authorize(
    op: &ControlOp,
    context: &ControlState,
    genesis: Option<OpHash>,
) -> std::result::Result<(), RejectReason> {
    if op.parents.is_empty() {
        // Genesis: the founder self-adds as admin and is the TOFU anchor. Any other
        // parentless op is not a genesis.
        return if genesis == Some(op.id()) {
            Ok(())
        } else {
            Err(RejectReason::Unauthorized)
        };
    }

    // Every non-genesis op must be authored by a current admin.
    if !context.is_admin(&op.author) {
        return Err(RejectReason::Unauthorized);
    }

    if violates_last_admin(op, context) {
        return Err(RejectReason::LastAdmin);
    }
    Ok(())
}

/// Well-formedness: never strip the last admin — whether by removing them, demoting
/// them with `ChangeRole`, or demoting them via an `AddMember` re-add of their
/// existing key at a lower role (`apply` overwrites an existing entry). Checked both
/// in the op's causal context ([`authorize`]) and against the running state at
/// application time (concurrent removals must not combine into zero admins).
fn violates_last_admin(op: &ControlOp, state: &ControlState) -> bool {
    match &op.kind {
        ControlOpKind::RemoveMember { public_key }
        | ControlOpKind::ChangeRole {
            public_key,
            role: TeamRole::Member,
        }
        | ControlOpKind::AddMember {
            public_key,
            role: TeamRole::Member,
            ..
        } => state.would_strip_last_admin(public_key),
        _ => false,
    }
}

/// Applies an authorized op to the resolved state.
fn apply(op: &ControlOp, state: &mut ControlState) {
    match &op.kind {
        ControlOpKind::AddMember {
            public_key,
            signing_identity,
            role,
        } => {
            state.members.insert(
                public_key.clone(),
                ResolvedMember {
                    public_key: public_key.clone(),
                    signing_identity: signing_identity.clone(),
                    role: *role,
                },
            );
        }
        ControlOpKind::RemoveMember { public_key } => {
            state.members.remove(public_key);
        }
        ControlOpKind::ChangeRole { public_key, role } => {
            if let Some(member) = state.members.get_mut(public_key) {
                member.role = *role;
            }
        }
        ControlOpKind::RotateDataKey { new_team_vk } => {
            state.data_key = Some(new_team_vk.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::teams::crypto;
    use crate::domain::teams::envelope::TeamPayload;
    use crate::domain::teams::model::TeamMember;

    /// A deterministic signing identity from a seed byte — stands in for the
    /// per-member key P0 derives from the age key. Returns (secret, base64 vk).
    fn identity(seed: u8) -> (ed25519_dalek::SigningKey, String) {
        let (sk, vk) = crypto::signing_keypair_from_seed(&[seed; 32]);
        (sk, crypto::verifying_key_to_base64(&vk))
    }

    /// The genesis op: a founder self-adds as admin (parentless, self-signed).
    fn genesis(founder_sk: &ed25519_dalek::SigningKey, founder_id: &str, pk: &str) -> ControlOp {
        ControlOp::signed(
            ControlOpKind::AddMember {
                public_key: pk.to_string(),
                signing_identity: founder_id.to_string(),
                role: TeamRole::Admin,
            },
            vec![],
            founder_sk,
        )
    }

    fn add(
        author_sk: &ed25519_dalek::SigningKey,
        parents: Vec<OpHash>,
        pk: &str,
        id: &str,
        role: TeamRole,
    ) -> ControlOp {
        ControlOp::signed(
            ControlOpKind::AddMember {
                public_key: pk.to_string(),
                signing_identity: id.to_string(),
                role,
            },
            parents,
            author_sk,
        )
    }

    fn rotate(author_sk: &ed25519_dalek::SigningKey, parents: Vec<OpHash>, vk: &str) -> ControlOp {
        ControlOp::signed(
            ControlOpKind::RotateDataKey {
                new_team_vk: vk.to_string(),
            },
            parents,
            author_sk,
        )
    }

    fn team_member(pk: &str, role: TeamRole, signing_identity: &str) -> TeamMember {
        TeamMember {
            public_key: pk.to_string(),
            name: format!("name-{pk}"),
            role,
            added_at: "2025-01-01T00:00:00Z".to_string(),
            signing_identity: signing_identity.to_string(),
        }
    }

    /// Asserts the folded authority matches the data-plane member set on the
    /// authority-relevant projection (public key → role + signing identity). The
    /// descriptive `name`/`added_at` are data-plane only and intentionally ignored.
    fn assert_parity(state: &ControlState, members: &[TeamMember]) {
        assert_eq!(
            state.member_count(),
            members.len(),
            "member counts must match"
        );
        for m in members {
            let resolved = state
                .member(&m.public_key)
                .unwrap_or_else(|| panic!("member {} missing from the fold", m.public_key));
            assert_eq!(resolved.role, m.role, "role parity for {}", m.public_key);
            assert_eq!(
                resolved.signing_identity, m.signing_identity,
                "identity parity for {}",
                m.public_key
            );
        }

        // The iterator view exposes exactly the same set of public keys.
        let folded_keys: std::collections::BTreeSet<&str> =
            state.members().map(|m| m.public_key.as_str()).collect();
        let data_keys: std::collections::BTreeSet<&str> =
            members.iter().map(|m| m.public_key.as_str()).collect();
        assert_eq!(
            folded_keys, data_keys,
            "the member iterator matches the set"
        );
    }

    /// PARITY with the data plane. A control log built to mirror a team's member set
    /// folds to exactly that member set/roles — the invariant the write path maintains
    /// now that the fold is the authoritative source of membership.
    #[test]
    fn fold_has_parity_with_data_plane_members() {
        let (f_sk, f_id) = identity(1);
        let (_m1_sk, m1_id) = identity(2);
        let (_m2_sk, m2_id) = identity(3);

        let members = vec![
            team_member("age-f", TeamRole::Admin, &f_id),
            team_member("age-m1", TeamRole::Member, &m1_id),
            team_member("age-m2", TeamRole::Admin, &m2_id),
        ];
        let payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "Team".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members.clone(),
            rotation_generation: 0,
        };

        // Founder admin authors every membership op (the only admin at first).
        let g = genesis(&f_sk, &f_id, "age-f");
        let a1 = add(&f_sk, vec![g.id()], "age-m1", &m1_id, TeamRole::Member);
        let a2 = add(&f_sk, vec![a1.id()], "age-m2", &m2_id, TeamRole::Admin);

        let r = resolve(&[g, a1, a2]);
        assert_parity(&r.state, &payload.members);
    }

    /// DETERMINISM — the fold depends only on the SET of ops. A shuffled input
    /// yields the same resolved state (and the same applied order).
    #[test]
    fn fold_is_permutation_invariant() {
        let (f_sk, f_id) = identity(1);
        let (_m1_sk, m1_id) = identity(2);
        let (_m2_sk, m2_id) = identity(3);

        let g = genesis(&f_sk, &f_id, "age-f");
        let a1 = add(&f_sk, vec![g.id()], "age-m1", &m1_id, TeamRole::Member);
        let a2 = add(&f_sk, vec![a1.id()], "age-m2", &m2_id, TeamRole::Admin);
        let rk = rotate(&f_sk, vec![a2.id()], "DATAKEY-1");

        let forward = resolve(&[g.clone(), a1.clone(), a2.clone(), rk.clone()]);
        let shuffled = resolve(&[rk, a2, g, a1]);

        assert_eq!(forward.state, shuffled.state, "state is order-independent");
        assert_eq!(
            forward.applied, shuffled.applied,
            "applied order is deterministic"
        );
        assert_eq!(forward.state.data_key(), Some("DATAKEY-1"));
    }

    /// NON-ADMIN op rejected in its causal context — the C2 property and the core of
    /// the #4 fix. A `RotateDataKey` signed by a (non-admin) member's identity has no
    /// effect; an admin-signed one does. The forged rotation never establishes a key.
    #[test]
    fn non_admin_rotate_data_key_is_rejected() {
        let (f_sk, f_id) = identity(1);
        let (m_sk, m_id) = identity(2);

        let g = genesis(&f_sk, &f_id, "age-f");
        let am = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Member);

        // The non-admin member tries to rotate the data key.
        let evil = rotate(&m_sk, vec![am.id()], "EVIL");
        // The admin founder legitimately rotates from the same context.
        let good = rotate(&f_sk, vec![am.id()], "GOOD");

        let r = resolve(&[g, am, evil.clone(), good.clone()]);
        assert_eq!(
            r.state.data_key(),
            Some("GOOD"),
            "only the admin-authored rotation establishes the data key"
        );
        assert!(
            r.rejected
                .iter()
                .any(|(id, why)| *id == evil.id() && *why == RejectReason::Unauthorized),
            "the non-admin rotation must be rejected as unauthorized"
        );
        assert!(r.applied.contains(&good.id()));
    }

    /// A non-admin cannot add or promote members either.
    #[test]
    fn non_admin_membership_change_is_rejected() {
        let (f_sk, f_id) = identity(1);
        let (m_sk, m_id) = identity(2);

        let g = genesis(&f_sk, &f_id, "age-f");
        let am = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Member);

        // Member tries to admit an accomplice as admin.
        let (_x_sk, x_id) = identity(9);
        let evil = add(&m_sk, vec![am.id()], "age-x", &x_id, TeamRole::Admin);

        let r = resolve(&[g, am, evil.clone()]);
        assert!(r.state.member("age-x").is_none(), "accomplice not admitted");
        assert!(
            r.rejected
                .iter()
                .any(|(id, why)| *id == evil.id() && *why == RejectReason::Unauthorized)
        );
    }

    /// MISSING PARENTS — an op whose parent was never delivered is buffered as
    /// pending, not applied, and so is its descendant (transitive).
    #[test]
    fn ops_with_missing_parents_are_pending_transitively() {
        let (f_sk, f_id) = identity(1);
        let (_m_sk, m_id) = identity(2);
        let (_x_sk, x_id) = identity(3);

        let g = genesis(&f_sk, &f_id, "age-f");

        // `orphan` references a parent hash that is absent from the log.
        let absent = OpHash::from_hex(&"cd".repeat(32)).unwrap();
        let orphan = add(&f_sk, vec![absent], "age-m", &m_id, TeamRole::Member);
        // `child` depends on the orphan, so it can't apply either.
        let child = add(&f_sk, vec![orphan.id()], "age-x", &x_id, TeamRole::Member);

        let r = resolve(&[g.clone(), orphan.clone(), child.clone()]);

        assert!(r.pending.contains(&orphan.id()), "orphan is pending");
        assert!(
            r.pending.contains(&child.id()),
            "the orphan's descendant is pending too"
        );
        assert!(r.state.member("age-m").is_none());
        assert!(r.state.member("age-x").is_none());
        // Only the founder (genesis) is resolved.
        assert_parity(&r.state, &[team_member("age-f", TeamRole::Admin, &f_id)]);
    }

    /// A signature-invalid op is rejected and never indexed into the DAG.
    #[test]
    fn signature_invalid_op_is_rejected() {
        let (f_sk, f_id) = identity(1);
        let g = genesis(&f_sk, &f_id, "age-f");

        let (_m_sk, m_id) = identity(2);
        let mut forged = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Member);
        forged.signature = crypto::verifying_key_to_base64(&f_sk.verifying_key()); // junk

        let r = resolve(&[g, forged.clone()]);
        assert!(r.state.member("age-m").is_none());
        assert!(
            r.rejected
                .iter()
                .any(|(id, why)| *id == forged.id() && *why == RejectReason::BadSignature)
        );
    }

    /// The genesis op is valid only as a self-added admin into an empty state; a
    /// second parentless op is not a genesis and is rejected.
    #[test]
    fn only_one_self_signed_genesis_is_accepted() {
        let (f_sk, f_id) = identity(1);
        let (f2_sk, f2_id) = identity(2);

        let g = genesis(&f_sk, &f_id, "age-f");
        let g2 = genesis(&f2_sk, &f2_id, "age-f2");

        let r = resolve(&[g.clone(), g2.clone()]);
        assert_eq!(
            r.state.member_count(),
            1,
            "exactly one genesis takes effect"
        );
        // Deterministic which one wins (lowest id), but the other is rejected.
        assert_eq!(r.applied.len(), 1);
        assert_eq!(r.rejected.len(), 1);
        assert_eq!(r.rejected[0].1, RejectReason::Unauthorized);
    }

    /// A parentless op that is not a self-added admin is not a valid genesis.
    #[test]
    fn parentless_non_self_admin_is_not_a_genesis() {
        let (f_sk, f_id) = identity(1);
        let (_m_sk, m_id) = identity(2);

        // Founder tries to add SOMEONE ELSE as the parentless root.
        let bad = add(&f_sk, vec![], "age-m", &m_id, TeamRole::Admin);
        let r = resolve(std::slice::from_ref(&bad));
        assert_eq!(r.state.member_count(), 0);
        assert!(
            r.rejected
                .iter()
                .any(|(id, why)| *id == bad.id() && *why == RejectReason::Unauthorized)
        );

        // Founder self-adds but as a mere member — also not a valid genesis.
        let bad2 = add(&f_sk, vec![], "age-f", &f_id, TeamRole::Member);
        let r2 = resolve(std::slice::from_ref(&bad2));
        assert_eq!(r2.state.member_count(), 0);
    }

    /// The last-admin guard blocks both removing and demoting the sole admin.
    #[test]
    fn last_admin_cannot_be_removed_or_demoted() {
        let (f_sk, f_id) = identity(1);
        let g = genesis(&f_sk, &f_id, "age-f");

        let remove = ControlOp::signed(
            ControlOpKind::RemoveMember {
                public_key: "age-f".to_string(),
            },
            vec![g.id()],
            &f_sk,
        );
        let r = resolve(&[g.clone(), remove.clone()]);
        assert!(r.state.member("age-f").is_some(), "sole admin not removed");
        assert!(
            r.rejected
                .iter()
                .any(|(id, why)| *id == remove.id() && *why == RejectReason::LastAdmin)
        );

        let demote = ControlOp::signed(
            ControlOpKind::ChangeRole {
                public_key: "age-f".to_string(),
                role: TeamRole::Member,
            },
            vec![g.id()],
            &f_sk,
        );
        let r2 = resolve(&[g, demote.clone()]);
        assert_eq!(r2.state.member("age-f").unwrap().role, TeamRole::Admin);
        assert!(
            r2.rejected
                .iter()
                .any(|(id, why)| *id == demote.id() && *why == RejectReason::LastAdmin)
        );
    }

    /// An admin can remove another member, and `ChangeRole` updates a role; with two
    /// admins, one may be demoted (the guard only protects the *last* admin).
    #[test]
    fn admin_can_remove_and_change_roles() {
        let (f_sk, f_id) = identity(1);
        let (_m_sk, m_id) = identity(2);

        let g = genesis(&f_sk, &f_id, "age-f");
        let am = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Admin);
        // Now two admins: demote m.
        let demote = ControlOp::signed(
            ControlOpKind::ChangeRole {
                public_key: "age-m".to_string(),
                role: TeamRole::Member,
            },
            vec![am.id()],
            &f_sk,
        );
        let r = resolve(&[g.clone(), am.clone(), demote.clone()]);
        assert_eq!(r.state.member("age-m").unwrap().role, TeamRole::Member);
        assert!(r.applied.contains(&demote.id()));

        // Remove m entirely.
        let remove = ControlOp::signed(
            ControlOpKind::RemoveMember {
                public_key: "age-m".to_string(),
            },
            vec![demote.id()],
            &f_sk,
        );
        let r2 = resolve(&[g, am, demote, remove.clone()]);
        assert!(r2.state.member("age-m").is_none());
        assert!(r2.applied.contains(&remove.id()));
    }

    /// The last-admin guard also covers an `AddMember` re-add: re-adding the sole
    /// admin's own key at a lower role would overwrite their entry to Member and brick
    /// the team (zero admins). It must be rejected just like the equivalent
    /// `ChangeRole` demotion.
    #[test]
    fn add_member_readd_cannot_demote_last_admin() {
        let (f_sk, f_id) = identity(1);
        let g = genesis(&f_sk, &f_id, "age-f");

        // Re-add the sole admin's own key as a mere Member.
        let readd = add(&f_sk, vec![g.id()], "age-f", &f_id, TeamRole::Member);
        let r = resolve(&[g, readd.clone()]);

        assert_eq!(
            r.state.member("age-f").unwrap().role,
            TeamRole::Admin,
            "the sole admin must keep their role"
        );
        assert!(
            r.rejected
                .iter()
                .any(|(id, why)| *id == readd.id() && *why == RejectReason::LastAdmin),
            "an AddMember re-add that demotes the last admin must be rejected"
        );
    }

    /// A valid op and a tampered copy share the same id (the id excludes the
    /// signature), so the fold must keep `applied` and `rejected` disjoint and must
    /// not list the same bad-signature id twice.
    #[test]
    fn tampered_duplicate_keeps_applied_and_rejected_disjoint() {
        let (f_sk, f_id) = identity(1);
        let (_m_sk, m_id) = identity(2);
        let g = genesis(&f_sk, &f_id, "age-f");

        // A valid op and a same-content copy with a corrupted signature.
        let valid = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Member);
        let mut tampered = valid.clone();
        tampered.signature = crypto::verifying_key_to_base64(&f_sk.verifying_key()); // wrong length → invalid
        assert_eq!(
            tampered.id(),
            valid.id(),
            "tampering the signature keeps the id"
        );

        let r = resolve(&[g, valid.clone(), tampered]);

        assert!(r.applied.contains(&valid.id()), "the valid op takes effect");
        assert!(
            !r.rejected.iter().any(|(id, _)| *id == valid.id()),
            "its id must not also appear in rejected"
        );
        assert!(r.state.member("age-m").is_some());
    }

    /// Two corrupted copies of the same (never-valid) op collapse to a single
    /// bad-signature entry rather than appearing twice.
    #[test]
    fn duplicate_bad_signature_ops_are_deduped() {
        let (f_sk, f_id) = identity(1);
        let (_x_sk, x_id) = identity(2);
        let g = genesis(&f_sk, &f_id, "age-f");

        // No valid variant of this op is ever added — only two corrupted copies.
        let valid = add(&f_sk, vec![g.id()], "age-x", &x_id, TeamRole::Member);
        let mut bad1 = valid.clone();
        bad1.signature = crypto::verifying_key_to_base64(&f_sk.verifying_key());
        let bad2 = bad1.clone();

        let r = resolve(&[g, bad1, bad2]);

        assert_eq!(
            r.rejected
                .iter()
                .filter(|(id, why)| *id == valid.id() && *why == RejectReason::BadSignature)
                .count(),
            1,
            "duplicate bad-signature copies collapse to one entry"
        );
        assert!(r.state.member("age-x").is_none());
    }

    /// `union` is the deterministic CRDT merge of two logs: deduped by id, ordered
    /// by id, and independent of which side is which.
    #[test]
    fn union_merges_logs_deterministically() {
        let (f_sk, f_id) = identity(1);
        let (_m_sk, m_id) = identity(2);
        let g = genesis(&f_sk, &f_id, "age-f");
        let a = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Member);

        // Disjoint + overlapping inputs both yield the same 2-op set, either order.
        let left = union(&[g.clone(), a.clone()], std::slice::from_ref(&g));
        let right = union(std::slice::from_ref(&g), &[a.clone(), g.clone()]);
        assert_eq!(left.len(), 2, "duplicates collapse by id");
        assert_eq!(left, right, "union is order-independent");
        // Folding the merged log reproduces the member set.
        assert!(resolve(&left).state.member("age-m").is_some());
    }

    /// A same-id tampered twin (the id excludes the signature) must never evict the
    /// valid op in a merge, even when its signature sorts lexicographically smaller.
    #[test]
    fn union_keeps_the_valid_op_over_a_same_id_tampered_twin() {
        let (f_sk, f_id) = identity(1);
        let (_m_sk, m_id) = identity(2);
        let g = genesis(&f_sk, &f_id, "age-f");
        let valid = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Member);

        // Same content (hence same id), empty signature — invalid and lex-smallest.
        let mut twin = valid.clone();
        twin.signature = String::new();
        assert_eq!(twin.id(), valid.id());
        assert!(!twin.verify());
        assert!(twin.signature < valid.signature, "the twin sorts smaller");

        // Whichever side the twin is on, the valid op survives and still folds.
        for merged in [
            union(&[g.clone(), valid.clone()], std::slice::from_ref(&twin)),
            union(std::slice::from_ref(&twin), &[g.clone(), valid.clone()]),
        ] {
            assert!(
                resolve(&merged).state.member("age-m").is_some(),
                "the valid op must survive the union and apply"
            );
        }
    }

    /// Two valid ops that share an id but stored their parents in different orders
    /// merge to byte-identical logs regardless of side (parent canonicalization).
    #[test]
    fn union_is_byte_identical_despite_parent_order() {
        let (sk, _) = crypto::signing_keypair_from_seed(&[5u8; 32]);
        let p1 = OpHash::from_hex(&"11".repeat(32)).unwrap();
        let p2 = OpHash::from_hex(&"22".repeat(32)).unwrap();

        let canonical = ControlOp::signed(
            ControlOpKind::RemoveMember {
                public_key: "age-x".to_string(),
            },
            vec![p1, p2],
            &sk,
        );
        // A wire copy with the parents reordered: same id + signature, valid.
        let mut reordered = canonical.clone();
        reordered.parents = vec![p2, p1];
        assert_eq!(reordered.id(), canonical.id());
        assert!(reordered.verify());

        let left = union(
            std::slice::from_ref(&canonical),
            std::slice::from_ref(&reordered),
        );
        let right = union(
            std::slice::from_ref(&reordered),
            std::slice::from_ref(&canonical),
        );
        assert_eq!(
            serde_json::to_vec(&left).unwrap(),
            serde_json::to_vec(&right).unwrap(),
            "the merged log must be byte-identical regardless of merge order"
        );
    }

    fn remove(author_sk: &ed25519_dalek::SigningKey, parents: Vec<OpHash>, pk: &str) -> ControlOp {
        ControlOp::signed(
            ControlOpKind::RemoveMember {
                public_key: pk.to_string(),
            },
            parents,
            author_sk,
        )
    }

    /// REMOVE-WINS (§5.3) — the P2.4 core. A removed admin (A1) forks the DAG at the
    /// pre-removal head and authors sibling ops there (admit an accomplice as admin,
    /// rotate the data key through them). The survivor's branch removes A1 and rotates
    /// to VK-NEW. The fold of the UNION must invalidate every op authored by A1
    /// concurrently with its removal — and, by cascade, the accomplice's ops — so the
    /// accomplice never becomes a member and the data key is the survivor's.
    ///
    /// The attacker ops are GROUND (the attacker freely varies their content, here the
    /// accomplice key) so they sort BEFORE the removal in the deterministic topo order:
    /// the adversarial ordering a hash-tiebreak accumulator resolves in the attacker's
    /// favor. Remove-wins must be immune to that ordering.
    #[test]
    fn remove_wins_invalidates_a_removed_admins_concurrent_ops_and_cascades() {
        let (a1_sk, a1_id) = identity(1);
        let (a2_sk, a2_id) = identity(2);
        let (acc_sk, acc_id) = identity(3);

        // Shared prefix: A1 founds, adds A2 as admin.
        let g = genesis(&a1_sk, &a1_id, "age-a1");
        let add_a2 = add(&a1_sk, vec![g.id()], "age-a2", &a2_id, TeamRole::Admin);
        let head = vec![add_a2.id()];

        // Survivor branch (A2): remove A1, rotate to VK-NEW.
        let rm_a1 = remove(&a2_sk, head.clone(), "age-a1");
        let rot_new = rotate(&a2_sk, vec![rm_a1.id()], "VK-NEW");

        // Attacker branch (A1, concurrent with its own removal): admit an accomplice
        // as admin; the accomplice rotates the data key. Grind the accomplice key so
        // (a) the accomplice admission sorts before the removal and (b) the accomplice
        // rotation sorts after the survivor's rotation — the worst-case ordering.
        let (add_acc, rot_acc) = (0..10_000)
            .map(|i| {
                let acc_pk = format!("age-acc-{i}");
                let add_acc = add(&a1_sk, head.clone(), &acc_pk, &acc_id, TeamRole::Admin);
                let rot_acc = rotate(&acc_sk, vec![add_acc.id()], "VK-EVIL");
                (add_acc, rot_acc)
            })
            .find(|(add_acc, rot_acc)| add_acc.id() < rm_a1.id() && rot_acc.id() > rot_new.id())
            .expect("grinding an adversarial ordering must succeed");
        let acc_pk = match &add_acc.kind {
            ControlOpKind::AddMember { public_key, .. } => public_key.clone(),
            _ => unreachable!(),
        };

        let ops = vec![
            g,
            add_a2,
            rm_a1.clone(),
            rot_new.clone(),
            add_acc.clone(),
            rot_acc.clone(),
        ];
        let r = resolve(&ops);

        assert!(
            r.state.member("age-a1").is_none(),
            "the removed admin is gone"
        );
        assert!(
            r.state.member(&acc_pk).is_none(),
            "the accomplice admitted by the removed admin's concurrent op never joins"
        );
        assert_eq!(
            r.state.data_key(),
            Some("VK-NEW"),
            "the survivor's rotation is the data key — the forged one is invalidated"
        );
        assert!(
            r.rejected
                .iter()
                .any(|(id, why)| *id == add_acc.id() && *why == RejectReason::RemovedAuthor),
            "the removed admin's concurrent op is struck by remove-wins"
        );
        assert!(
            r.rejected.iter().any(|(id, _)| *id == rot_acc.id()),
            "the accomplice's rotation falls with the cascade"
        );
        assert!(r.applied.contains(&rm_a1.id()));
        assert!(r.applied.contains(&rot_new.id()));

        // Permutation invariance holds for the conflicting fork too.
        let shuffled = resolve(&[
            rot_acc.clone(),
            rm_a1.clone(),
            add_acc.clone(),
            ops[1].clone(),
            rot_new.clone(),
            ops[0].clone(),
        ]);
        assert_eq!(shuffled.state, r.state, "resolution is order-independent");
        assert_eq!(shuffled.applied, r.applied);
    }

    /// MUTUAL concurrent removals (A1 removes A2 while A2 removes A1) resolve
    /// deterministically and symmetrically to the MORE SENIOR author's removal
    /// (§5.3 departage): the founder's removal wins, the junior's is struck as
    /// authored by a member the winning removal revoked. Same result on every peer,
    /// whichever side the ops arrive from.
    #[test]
    fn mutual_concurrent_removals_resolve_to_the_senior_author() {
        let (a1_sk, a1_id) = identity(1);
        let (a2_sk, a2_id) = identity(2);

        let g = genesis(&a1_sk, &a1_id, "age-a1");
        let add_a2 = add(&a1_sk, vec![g.id()], "age-a2", &a2_id, TeamRole::Admin);
        let head = vec![add_a2.id()];

        let rm_a2 = remove(&a1_sk, head.clone(), "age-a2");
        let rm_a1 = remove(&a2_sk, head, "age-a1");

        let forward = resolve(&[g.clone(), add_a2.clone(), rm_a2.clone(), rm_a1.clone()]);
        let backward = resolve(&[rm_a1.clone(), rm_a2.clone(), add_a2, g]);
        assert_eq!(forward.state, backward.state, "symmetric across peers");
        assert_eq!(forward.applied, backward.applied);

        // The founder (rank 1) out-ranks A2 (rank 2): A1's removal applies, A2's is
        // struck — regardless of how the two ops' hashes happen to sort.
        assert!(
            forward.applied.contains(&rm_a2.id()),
            "the senior removal applies"
        );
        assert!(
            forward
                .rejected
                .iter()
                .any(|(id, why)| *id == rm_a1.id() && *why == RejectReason::RemovedAuthor),
            "the junior removal is struck (its author was removed by the senior's)"
        );
        assert!(forward.state.member("age-a1").is_some(), "the senior stays");
        assert!(
            forward.state.member("age-a2").is_none(),
            "the junior is out"
        );
    }

    /// A junior admin cannot win a mutual-removal fork by GRINDING their op hashes:
    /// removal precedence is the author's seniority, not the op id. The junior mints
    /// junk parent ops until their counter-removal's id sorts BELOW the senior's
    /// removal id (the ordering a hash-first tiebreak would let them win — and our
    /// tombstone even hands a removed admin the legit removal's hash to grind
    /// against); the senior's removal must still prevail.
    #[test]
    fn a_ground_junior_counter_removal_cannot_beat_seniority() {
        let (a1_sk, a1_id) = identity(1);
        let (a2_sk, a2_id) = identity(2);

        let g = genesis(&a1_sk, &a1_id, "age-a1");
        let add_a2 = add(&a1_sk, vec![g.id()], "age-a2", &a2_id, TeamRole::Admin);
        let head = vec![add_a2.id()];

        // The senior removes the junior at the shared head.
        let rm_a2 = remove(&a1_sk, head.clone(), "age-a2");

        // The junior grinds: mint junk ops (freely re-mintable content) and cite one
        // as a parent until the counter-removal's id sorts below the senior's.
        let (junk, rm_a1) = (0..10_000)
            .map(|i| {
                let junk = rotate(&a2_sk, head.clone(), &format!("JUNK-{i}"));
                let rm_a1 = remove(&a2_sk, vec![add_a2.id(), junk.id()], "age-a1");
                (junk, rm_a1)
            })
            .find(|(_, rm_a1)| rm_a1.id() < rm_a2.id())
            .expect("grinding a smaller op id must succeed");

        let r = resolve(&[g, add_a2, rm_a2.clone(), junk.clone(), rm_a1.clone()]);
        assert!(
            r.applied.contains(&rm_a2.id()),
            "seniority decides, not the hash"
        );
        assert!(
            r.rejected
                .iter()
                .any(|(id, why)| *id == rm_a1.id() && *why == RejectReason::RemovedAuthor),
            "the ground counter-removal is struck"
        );
        assert!(
            r.rejected
                .iter()
                .any(|(id, why)| *id == junk.id() && *why == RejectReason::RemovedAuthor),
            "the junk grind material falls with it"
        );
        assert!(r.state.member("age-a1").is_some());
        assert!(r.state.member("age-a2").is_none());
    }

    /// COHERENCE of the strike set in a frustrated removal cycle (#3). Three admins
    /// at strictly increasing seniority (F rank 1 founds, admits B rank 2, B admits X
    /// rank 3) each emit a concurrent sibling removal forming an odd cycle: F removes
    /// B, B removes X, X removes F. Such a cycle has NO coherent Boolean strike
    /// fixpoint, so the fold must break it deterministically by seniority — and, above
    /// all, the result must be self-consistent: an op reported `RemovedAuthor` must be
    /// authored by a member who really is removed in the final state. The old monotone
    /// `struck` accumulator struck B's removal-of-X while leaving B present (a phantom
    /// "removed author"): the invariant this test pins.
    #[test]
    fn frustrated_removal_cycle_resolves_coherently_by_seniority() {
        let (f_sk, f_id) = identity(1);
        let (b_sk, b_id) = identity(2);
        let (x_sk, x_id) = identity(3);

        // F (rank 1) founds, admits B (rank 2); B admits X (rank 3).
        let g = genesis(&f_sk, &f_id, "age-f");
        let add_b = add(&f_sk, vec![g.id()], "age-b", &b_id, TeamRole::Admin);
        let add_x = add(&b_sk, vec![add_b.id()], "age-x", &x_id, TeamRole::Admin);
        let head = vec![add_x.id()];

        // Three concurrent sibling removals off the same head — the odd cycle.
        let rm_b = remove(&f_sk, head.clone(), "age-b"); // F removes B
        let rm_x = remove(&b_sk, head.clone(), "age-x"); // B removes X
        let rm_f = remove(&x_sk, head, "age-f"); // X removes F

        let r = resolve(&[g, add_b, add_x, rm_b.clone(), rm_x.clone(), rm_f.clone()]);

        // Seniority breaks the cycle: F's removal of B is the most senior and settles
        // first (immune thereafter); it strikes B's concurrent removal of X; X then
        // survives and removes F. The sole surviving admin is X.
        assert!(r.state.member("age-f").is_none(), "F is removed");
        assert!(r.state.member("age-b").is_none(), "B is removed");
        assert!(r.state.member("age-x").is_some(), "X survives");

        // COHERENCE: the only struck op is B's removal of X, and B genuinely is
        // removed — no phantom `RemovedAuthor` for a member present in the result.
        assert!(
            r.rejected
                .iter()
                .any(|(id, why)| *id == rm_x.id() && *why == RejectReason::RemovedAuthor),
            "B's removal of X is struck by remove-wins"
        );
        for (id, why) in &r.rejected {
            if *why == RejectReason::RemovedAuthor {
                let author = &[&rm_b, &rm_x, &rm_f]
                    .into_iter()
                    .find(|op| op.id() == *id)
                    .expect("struck op is one of the removals")
                    .author;
                let removed_pk = match author {
                    a if *a == f_id => "age-f",
                    a if *a == b_id => "age-b",
                    a if *a == x_id => "age-x",
                    _ => unreachable!(),
                };
                assert!(
                    r.state.member(removed_pk).is_none(),
                    "a struck op's author must actually be removed in the final state \
                     (coherence): {removed_pk} is still present"
                );
            }
        }
        assert!(r.applied.contains(&rm_b.id()), "F's removal of B applies");
        assert!(r.applied.contains(&rm_f.id()), "X's removal of F applies");
    }

    /// EQUAL-SENIORITY mutual removal (#2/#10): two admins added by the SAME sponsor
    /// share a rank, so the removal tiebreak cannot fall back to seniority — it must
    /// break on a value fixed BEFORE the conflict (the author's signing identity), not
    /// the grindable op id. The attacker (whichever admin's identity sorts LAST, so it
    /// should LOSE) grinds its counter-removal's op id BELOW the honest removal's; a
    /// hash-first tiebreak would hand the attacker the win, but the identity tiebreak
    /// must keep the honest, identity-first author the winner.
    #[test]
    fn equal_rank_mutual_removal_breaks_on_author_identity_not_op_id() {
        let (f_sk, f_id) = identity(1);
        let (a_sk, a_id) = identity(2);
        let (b_sk, b_id) = identity(3);

        // The identity that sorts FIRST is the one that must win the equal-rank fork.
        // Assign (honest, attacker) so the attacker is the identity-loser, then have it
        // grind — proving identity, not the op id, decides.
        let (honest_sk, honest_pk, honest_id, attacker_sk, attacker_pk) = if a_id < b_id {
            (&a_sk, "age-a", &a_id, &b_sk, "age-b")
        } else {
            (&b_sk, "age-b", &b_id, &a_sk, "age-a")
        };

        // F admits A and B — both rank 2 (same sponsor).
        let g = genesis(&f_sk, &f_id, "age-f");
        let add_a = add(&f_sk, vec![g.id()], "age-a", &a_id, TeamRole::Admin);
        let add_b = add(&f_sk, vec![add_a.id()], "age-b", &b_id, TeamRole::Admin);
        let head = vec![add_b.id()];

        // Honest (identity-first) removes the attacker at the shared head.
        let honest_rm = remove(honest_sk, head.clone(), attacker_pk);
        // Attacker grinds a concurrent counter-removal whose op id sorts BELOW the
        // honest removal's — the ordering that would win under a hash-first tiebreak.
        let (junk, attacker_rm) = (0..20_000)
            .map(|i| {
                let junk = rotate(attacker_sk, head.clone(), &format!("JUNK-{i}"));
                let attacker_rm = remove(attacker_sk, vec![add_b.id(), junk.id()], honest_pk);
                (junk, attacker_rm)
            })
            .find(|(_, attacker_rm)| attacker_rm.id() < honest_rm.id())
            .expect("grinding a smaller op id must succeed");
        assert!(
            *honest_id
                == if honest_pk == "age-a" {
                    a_id.clone()
                } else {
                    b_id.clone()
                }
        );

        let ops = vec![
            g,
            add_a,
            add_b,
            honest_rm.clone(),
            junk,
            attacker_rm.clone(),
        ];
        let r = resolve(&ops);

        // Identity beats the ground op id: the attacker is removed, the honest author
        // survives, and the attacker's counter-removal is struck.
        assert!(
            r.state.member(attacker_pk).is_none(),
            "the identity-loser (attacker) is removed despite grinding a smaller op id"
        );
        assert!(
            r.state.member(honest_pk).is_some(),
            "the identity-first honest author survives"
        );
        assert!(
            r.rejected
                .iter()
                .any(|(id, why)| *id == attacker_rm.id() && *why == RejectReason::RemovedAuthor),
            "the attacker's ground counter-removal is struck"
        );

        // Symmetric across peers: a shuffled input yields the same resolved state.
        let mut shuffled = ops.clone();
        shuffled.reverse();
        assert_eq!(
            resolve(&shuffled).state,
            r.state,
            "resolution is order-independent"
        );
    }

    /// CASCADE at depth ≥2 (#9): a removed admin's concurrent admission of an
    /// accomplice, who in turn admits a sub-accomplice, must ALL fall — the remove-wins
    /// strike cascades through the causal re-evaluation, not just one hop. A single-pass
    /// invalidation would leave the depth-2 op standing.
    #[test]
    fn remove_wins_cascade_reaches_depth_two() {
        let (a1_sk, a1_id) = identity(1);
        let (a2_sk, a2_id) = identity(2);
        let (acc_sk, acc_id) = identity(3);
        let (sub_sk, sub_id) = identity(4);

        let g = genesis(&a1_sk, &a1_id, "age-a1");
        let add_a2 = add(&a1_sk, vec![g.id()], "age-a2", &a2_id, TeamRole::Admin);
        let head = vec![add_a2.id()];

        // Survivor A2 removes A1.
        let rm_a1 = remove(&a2_sk, head.clone(), "age-a1");

        // Removed A1 forks: admits ACC (admin) concurrently; ACC admits SUB; SUB
        // rotates the data key. Depth-2 chain rooted at A1's struck admission.
        let add_acc = add(&a1_sk, head, "age-acc", &acc_id, TeamRole::Admin);
        let add_sub = add(
            &acc_sk,
            vec![add_acc.id()],
            "age-sub",
            &sub_id,
            TeamRole::Admin,
        );
        let rot_sub = rotate(&sub_sk, vec![add_sub.id()], "VK-EVIL");

        let r = resolve(&[
            g,
            add_a2,
            rm_a1.clone(),
            add_acc.clone(),
            add_sub.clone(),
            rot_sub.clone(),
        ]);

        assert!(
            r.state.member("age-a1").is_none(),
            "the removed admin is gone"
        );
        assert!(
            r.state.member("age-acc").is_none(),
            "the depth-1 accomplice never joins"
        );
        assert!(
            r.state.member("age-sub").is_none(),
            "the depth-2 sub-accomplice never joins either (cascade reaches it)"
        );
        assert_ne!(
            r.state.data_key(),
            Some("VK-EVIL"),
            "the sub-accomplice's forged rotation never establishes the data key"
        );
        assert!(
            r.applied.contains(&rm_a1.id()),
            "the legitimate removal applies"
        );
    }

    /// Concurrent self-removals of the only two admins cannot brick the team: each is
    /// authorized in its causal context (the other admin is still there), but applying
    /// both would leave zero admins — the application-time last-admin guard rejects
    /// the deterministically-later one.
    #[test]
    fn concurrent_removals_never_strip_all_admins() {
        let (a1_sk, a1_id) = identity(1);
        let (a2_sk, a2_id) = identity(2);

        let g = genesis(&a1_sk, &a1_id, "age-a1");
        let add_a2 = add(&a1_sk, vec![g.id()], "age-a2", &a2_id, TeamRole::Admin);
        let head = vec![add_a2.id()];

        // Each admin leaves (removes THEMSELF) concurrently.
        let leave_a1 = remove(&a1_sk, head.clone(), "age-a1");
        let leave_a2 = remove(&a2_sk, head, "age-a2");

        let r = resolve(&[g, add_a2, leave_a1.clone(), leave_a2.clone()]);
        assert_eq!(
            r.state.member_count(),
            1,
            "one self-removal applies, the other is guarded"
        );
        assert!(
            r.rejected
                .iter()
                .any(|(_, why)| *why == RejectReason::LastAdmin),
            "the second self-removal would strip the last admin"
        );
    }

    /// The causal/concurrent distinction: ops authored AFTER a causal re-add are NOT
    /// struck (the §9 anti-replay complement). A1 removes A2, later re-adds A2 as
    /// admin; A2 then rotates the data key — the removal is in the rotation's
    /// ancestry, not concurrent with it, so remove-wins does not fire.
    #[test]
    fn ops_after_a_causal_readd_are_not_struck() {
        let (a1_sk, a1_id) = identity(1);
        let (a2_sk, a2_id) = identity(2);

        let g = genesis(&a1_sk, &a1_id, "age-a1");
        let add_a2 = add(&a1_sk, vec![g.id()], "age-a2", &a2_id, TeamRole::Admin);
        let rm_a2 = remove(&a1_sk, vec![add_a2.id()], "age-a2");
        let readd_a2 = add(&a1_sk, vec![rm_a2.id()], "age-a2", &a2_id, TeamRole::Admin);
        let rot = rotate(&a2_sk, vec![readd_a2.id()], "VK-AFTER-READD");

        let r = resolve(&[g, add_a2, rm_a2, readd_a2, rot.clone()]);
        assert!(
            r.applied.contains(&rot.id()),
            "the re-added admin's op holds"
        );
        assert_eq!(r.state.data_key(), Some("VK-AFTER-READD"));
        assert_eq!(
            r.state.member("age-a2").unwrap().role,
            TeamRole::Admin,
            "the re-add stands"
        );
    }

    /// ATTRIBUTION (C4, §10 #3): every folded op is attributable to the identity that
    /// authored it — `applied` ids map back to ops whose `author` is the acting admin.
    #[test]
    fn applied_ops_expose_their_author() {
        let (f_sk, f_id) = identity(1);
        let (_m_sk, m_id) = identity(2);

        let g = genesis(&f_sk, &f_id, "age-f");
        let a1 = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Member);
        let ops = vec![g.clone(), a1.clone()];

        let r = resolve(&ops);
        for id in &r.applied {
            let op = ops
                .iter()
                .find(|o| o.id() == *id)
                .expect("applied op known");
            assert_eq!(op.author, f_id, "the founder authored every applied op");
        }
        assert_eq!(r.applied, vec![g.id(), a1.id()]);
    }

    /// `heads` is what the write path extends: empty for an empty log, the genesis
    /// for a fresh team, and the single latest op for a linear chain.
    #[test]
    fn heads_track_the_frontier_of_the_log() {
        let (f_sk, f_id) = identity(1);
        let (_m_sk, m_id) = identity(2);

        assert!(heads(&[]).is_empty(), "an empty log has no heads");

        let g = genesis(&f_sk, &f_id, "age-f");
        assert_eq!(
            heads(std::slice::from_ref(&g)),
            vec![g.id()],
            "genesis is the sole head"
        );

        let a1 = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Member);
        assert_eq!(
            heads(&[g, a1.clone()]),
            vec![a1.id()],
            "a linear chain's head is its latest op"
        );
    }
}
