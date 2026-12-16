//! Deterministic fold of the control-plane op-DAG into resolved team authority.
//!
//! `resolve` verifies every op, drops ops whose ancestry is incomplete (buffered as
//! `pending`), then resolves the DAG under the authorization policy of
//! ADR 0006/0007:
//!
//! 1. **Causal authorization**, every op is judged against the state folded
//!    from its OWN ancestry (the causal context its author saw), not a global
//!    linearization: the author must be an admin there, and removals/demotions must
//!    not strip the last admin. The genesis (the unique parentless founder self-add
//!    as admin; smallest id if a forged log carries several) self-authorizes.
//! 2. **Remove-wins (ADR 0007)**, an op authored by a member whose `RemoveMember` is
//!    CONCURRENT with it (neither in the other's ancestry) is struck: the removal
//!    dominates the fork. Striking cascades by re-evaluation (ops by members admitted
//!    through a struck op lose their authorization). Conflicting sibling removals
//!    (mutual removal) resolve to the MORE SENIOR author's ([`seniority_ranks`]):
//!    deterministic, symmetric, and not grindable, every peer picks the same winner.
//! 3. **Application**, the surviving ops are left-folded in one deterministic
//!    topological order (parents first, ties by id); a last-admin guard re-checked at
//!    application time keeps concurrent removals from folding to a zero-admin state.
//!
//! **Authoritative resolution.** This fold is the SOLE source of team authority,
//! consumed by `decrypt_team_blob` (data key + roles + membership) and the listener
//! (eviction, merge signing key, and the fork-authority gate that makes an eclipse
//! transient, defect #4's C1). The result is permutation-invariant and fail-closed:
//! it depends only on the SET of ops.

use std::collections::{BTreeMap, BTreeSet};

use super::op::{ControlOp, ControlOpKind, OpHash};
use crate::domain::teams::model::TeamRole;

mod authorization;
mod graph;
mod removals;
use authorization::{apply, causal_pass, violates_last_admin};
pub use graph::{genesis, heads, union};
use removals::remove_wins_next_strike;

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

    /// Whether `signing_identity` belongs to a current admin, the authority check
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
    /// was never delivered), and so are their descendants, sorted by id.
    pub pending: Vec<OpHash>,
}

/// Folds the op-DAG into the resolved team authority. Permutation-invariant: the
/// result depends only on the SET of ops, not their order in `ops`.
pub fn resolve(ops: &[ControlOp]) -> Resolution {
    let mut resolution = Resolution::default();

    // 1. Verify each op's signature + content integrity; index the valid ones by
    //    content id (deduping identical ids, the fold is idempotent). A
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

    // 2. Order complete histories and retain incomplete ones for later delivery.
    let (order, pending) = graph::topo_order(&known);
    resolution.pending = pending;

    // 3. Compute the causal context used for authorization and concurrent removals.
    let ancestry = graph::ancestry(&order, &known);

    // 4. Remove-wins settlement (§5.3), ordered by seniority. Re-run the causal
    //    pass, then settle ONE removal at a time, the most senior valid removal that
    //    still has un-struck concurrent victims, striking the ops its removed member
    //    authored concurrently with it. Re-evaluating from scratch cascades the strike
    //    (an admin admitted by a struck op loses authorization on the next pass).
    //
    //    A settled removal is EFFECTIVE and IMMUNE: a later (more junior) removal can
    //    never strike it back. This is what makes the strike set coherent by
    //    construction, a frustrated cycle of mutual concurrent removals (F removes B,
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

    // 5. Left-fold the surviving ops in the deterministic order. Authorization was
    //    causal (step 4); the only check re-evaluated against the RUNNING merged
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
    // variant exists in the DAG its outcome is authoritative, drop the bad-signature
    // copy so the two sets stay disjoint, then collapse identical entries (e.g. two
    // tampered copies of the same op).
    resolution
        .rejected
        .retain(|(id, reason)| *reason != RejectReason::BadSignature || !known.contains_key(id));
    resolution.rejected.sort_by_key(|(id, _)| *id);
    resolution.rejected.dedup();
    resolution
}

#[cfg(test)]
mod tests;
