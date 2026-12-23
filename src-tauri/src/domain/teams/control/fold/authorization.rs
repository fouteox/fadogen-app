use super::*;

/// One causal-authorization pass over the DAG (excluding the `struck` ops).
pub(super) struct CausalPass {
    /// Ops authorized in their causal context, ready for application.
    pub(super) valid: BTreeSet<OpHash>,
    /// Ops rejected by the §5.2 policy (unauthorized author / last-admin guard),
    /// with the reason.
    pub(super) rejected: Vec<(OpHash, RejectReason)>,
    /// The valid ops that end a membership or an admin role, in topo order.
    pub(super) revocations: Vec<Revocation>,
}

/// Runs the §5.2 causal authorization over every non-struck op, in topo order:
/// each op is judged against the state folded from its own (valid) ancestry, the
/// team as its author saw it, so concurrent branches don't affect each other's
/// authorization. Parents precede children in `order`, so each ancestor's validity
/// is settled before it is needed.
pub(super) fn causal_pass(
    order: &[OpHash],
    known: &BTreeMap<OpHash, &ControlOp>,
    ancestry: &BTreeMap<OpHash, BTreeSet<OpHash>>,
    struck: &BTreeSet<OpHash>,
) -> CausalPass {
    let genesis = winning_genesis(order, known, struck);
    let mut pass = CausalPass {
        valid: BTreeSet::new(),
        rejected: Vec::new(),
        revocations: Vec::new(),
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
                pass.revocations.extend(revocation(*id, op, &context));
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
/// as admin. A forged log carrying several such roots resolves to the smallest id,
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

    if let ControlOpKind::AddMember {
        public_key,
        signing_identity,
        ..
    } = &op.kind
        && context.rebinds(public_key, signing_identity)
    {
        return Err(RejectReason::IdentityConflict);
    }

    if let Some(target) = ended_admin(op, context)
        && !context.may_end_admin_role(&op.author, &target.public_key)
    {
        return Err(RejectReason::NotSenior);
    }

    if violates_last_admin(op, context) {
        return Err(RejectReason::LastAdmin);
    }
    Ok(())
}

/// The admin of `state` whose role `op` ends, whether by removing them, demoting them
/// with `ChangeRole`, or demoting them via an `AddMember` re-add of their existing key
/// at a lower role ([`apply`] overwrites an existing entry).
fn ended_admin<'a>(op: &ControlOp, state: &'a ControlState) -> Option<&'a ResolvedMember> {
    let (ControlOpKind::RemoveMember { public_key }
    | ControlOpKind::ChangeRole {
        public_key,
        role: TeamRole::Member,
    }
    | ControlOpKind::AddMember {
        public_key,
        role: TeamRole::Member,
        ..
    }) = &op.kind
    else {
        return None;
    };
    state
        .member(public_key)
        .filter(|member| member.role == TeamRole::Admin)
}

/// Well-formedness: never strip the last admin. Checked both in the op's causal context
/// ([`authorize`]) and against the running state at application time (concurrent
/// revocations must not combine into zero admins).
pub(super) fn violates_last_admin(op: &ControlOp, state: &ControlState) -> bool {
    ended_admin(op, state).is_some() && state.admin_count() == 1
}

/// The revocation an authorized op carries: the removal of a member, or the end of an
/// admin's role. It targets every identity the member's key was admitted under, so that
/// none of them can still author ops concurrently with it.
fn revocation(id: OpHash, op: &ControlOp, context: &ControlState) -> Option<Revocation> {
    let target = match &op.kind {
        ControlOpKind::RemoveMember { public_key } => context.member(public_key),
        _ => ended_admin(op, context),
    }?;
    Some(Revocation {
        id,
        author: op.author.clone(),
        author_rank: context.rank(&op.author),
        revoked: context
            .identities
            .get(&target.public_key)
            .cloned()
            .unwrap_or_default(),
    })
}

/// Applies an authorized op to the resolved state.
pub(super) fn apply(op: &ControlOp, state: &mut ControlState) {
    match &op.kind {
        ControlOpKind::AddMember {
            public_key,
            signing_identity,
            role,
        } => {
            // The author of a valid non-genesis op is an admin of its causal context, so
            // their own admission comes earlier in the order and has a rank.
            let rank = if op.parents.is_empty() {
                FOUNDER_RANK
            } else {
                state.rank(&op.author).saturating_add(1)
            };
            state
                .ranks
                .entry(signing_identity.clone())
                .and_modify(|known| *known = rank.min(*known))
                .or_insert(rank);
            state
                .identities
                .entry(public_key.clone())
                .or_default()
                .insert(signing_identity.clone());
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
