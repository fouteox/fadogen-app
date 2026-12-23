//! Deterministic fold of the control-plane op-DAG into resolved team authority.
//!
//! `resolve` verifies every op, drops ops whose ancestry is incomplete (buffered as
//! `pending`), then resolves the DAG under the authorization policy of
//! ADR 0006/0007:
//!
//! 1. **Causal authorization**, every op is judged against the state folded
//!    from its OWN ancestry (the causal context its author saw), not a global
//!    linearization: the author must be an admin there, and an admin's role can only be
//!    ended by a strictly more senior admin ([`ControlState::rank`]) or by themself,
//!    never the last admin's. The genesis (the unique parentless founder self-add as
//!    admin; smallest id if a forged log carries several) self-authorizes.
//! 2. **Remove-wins (ADR 0007)**, an op authored by a member whose revocation (their
//!    removal, or the end of their admin role) is CONCURRENT with it (neither in the
//!    other's ancestry) is struck: the revocation dominates the fork. Striking cascades
//!    by re-evaluation (ops by members admitted through a struck op lose their
//!    authorization). Revocations settle from the MOST SENIOR author down:
//!    deterministic, symmetric, and not grindable, every peer resolves the same way.
//! 3. **Application**, the surviving ops are left-folded in one deterministic
//!    topological order (parents first, ties by id); a last-admin guard re-checked at
//!    application time keeps concurrent revocations from folding to a zero-admin state.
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
use removals::{Revocation, remove_wins_next_strike};

/// Seniority rank of the founder, whom no other admin can revoke.
const FOUNDER_RANK: u64 = 1;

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
    /// Seniority rank of every signing identity ever admitted (see [`Self::rank`]).
    ranks: BTreeMap<String, u64>,
    /// Every signing identity each age public key was ever admitted under.
    identities: BTreeMap<String, BTreeSet<String>>,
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

    /// Seniority rank of a signing identity: the founder has rank 1 and a member admitted
    /// by a rank-`i` admin has rank `i + 1` (Kleppmann's scheme, PaPoC'25). Among several
    /// admissions the most senior sponsor counts, so that no junior re-add lowers it and
    /// the order of concurrent ones is irrelevant. An identity never admitted ranks below
    /// everyone.
    fn rank(&self, signing_identity: &str) -> u64 {
        self.ranks
            .get(signing_identity)
            .copied()
            .unwrap_or(u64::MAX)
    }

    /// Whether `author` may remove or demote the member with this age public key as far
    /// as seniority goes: an admin's role is only ended by a strictly more senior admin,
    /// or by themself. Between equals neither revocation could be made final, since the
    /// revoked admin could always sign a concurrent one from an earlier head.
    pub fn may_end_admin_role(&self, author: &str, public_key: &str) -> bool {
        self.member(public_key).is_none_or(|target| {
            target.role != TeamRole::Admin
                || target.signing_identity == author
                || self.rank(author) < self.rank(&target.signing_identity)
        })
    }

    /// Whether admitting `signing_identity` under `public_key` would change the identity
    /// pinned to a member, or give one member's identity to another.
    fn rebinds(&self, public_key: &str, signing_identity: &str) -> bool {
        self.members.values().any(|member| {
            (member.public_key == public_key) != (member.signing_identity == signing_identity)
        })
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
    /// The op would end the admin role of someone its author is not strictly senior to.
    NotSenior,
    /// The op would admit a key under an identity that conflicts with a present member's.
    IdentityConflict,
    /// The op would leave the team with no admin (removal/demotion of the last one).
    LastAdmin,
    /// Remove-wins (§5.3): the op is authored by a member whose removal or demotion is
    /// CONCURRENT with it (neither is in the other's ancestry), so the revocation
    /// dominates and the op is invalidated.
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
    // Verify each op's signature + content integrity; index the valid ones by content id
    // (deduping identical ids, the fold is idempotent). A signature-invalid op never
    // enters the DAG.
    let mut known: BTreeMap<OpHash, &ControlOp> = BTreeMap::new();
    let mut forged: BTreeSet<OpHash> = BTreeSet::new();
    for op in ops {
        let id = op.id();
        if op.verify() {
            known.insert(id, op);
        } else {
            forged.insert(id);
        }
    }

    // A signature-invalid op shares its id with any valid same-content variant (the id
    // excludes the signature, op.rs). When a valid variant exists in the DAG its outcome
    // is authoritative, which keeps `applied` and `rejected` disjoint.
    let mut resolution = fold_verified(&known);
    resolution.rejected.extend(
        forged
            .into_iter()
            .filter(|id| !known.contains_key(id))
            .map(|id| (id, RejectReason::BadSignature)),
    );
    resolution.rejected.sort_by_key(|(id, _)| *id);
    resolution
}

/// Folds ops whose signatures are verified, indexed by content id.
fn fold_verified(known: &BTreeMap<OpHash, &ControlOp>) -> Resolution {
    let mut resolution = Resolution::default();

    // 1. Order complete histories and retain incomplete ones for later delivery.
    let (order, pending) = graph::topo_order(known);
    resolution.pending = pending;

    // 2. Compute the causal context used for authorization and concurrent removals.
    let ancestry = graph::ancestry(&order, known);

    // 3. Remove-wins settlement (§5.3), ordered by seniority. Re-run the causal
    //    pass, then settle ONE revocation at a time, the most senior valid one that
    //    still has un-struck concurrent victims, striking the ops its target authored
    //    concurrently with it. Re-evaluating from scratch cascades the strike (an admin
    //    admitted by a struck op loses authorization on the next pass).
    //
    //    A settled revocation is EFFECTIVE and IMMUNE: a later (more junior) one can
    //    never strike it back, so a struck op's author really is revoked in the final
    //    state. Every round strikes at least one more op, so this terminates.
    let mut struck: BTreeSet<OpHash> = BTreeSet::new();
    let mut settled: BTreeSet<OpHash> = BTreeSet::new();
    let pass = loop {
        let pass = causal_pass(&order, known, &ancestry, &struck);
        match remove_wins_next_strike(&order, known, &ancestry, &pass, &settled) {
            Some((revocation, victims)) => {
                settled.insert(revocation);
                struck.extend(victims);
            }
            None => break pass,
        }
    };
    resolution
        .rejected
        .extend(struck.iter().map(|id| (*id, RejectReason::RemovedAuthor)));
    resolution.rejected.extend(pass.rejected);

    // 4. Left-fold the surviving ops in the deterministic order. Authorization was
    //    causal (step 3); the only check re-evaluated against the RUNNING merged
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

    resolution
}

#[cfg(test)]
mod tests;
