use super::*;

/// The genesis op of a log: the unique parentless op (the founder's self-signed
/// `AddMember`, the control-plane TOFU anchor). Returns `None` if there is not
/// exactly one parentless op, a malformed or forged log has zero or several, and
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

/// Merges two control logs into one, the CRDT merge of a grow-only op set. The
/// result is the union deduplicated by content id and ordered by id, so two peers
/// merging the same pair (in either order) produce byte-identical logs. Each op is
/// [canonicalized](ControlOp::canonicalized) first so two same-id variants that
/// differ only in parent order/duplicates collapse to identical bytes. On an id
/// collision the choice is [`supersedes`]: a variant that VERIFIES always beats a
/// non-verifying one (so a same-id forged/tampered twin can never evict a valid op,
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
/// merge whenever one exists; ties (both valid, hence byte-identical for honest
/// peers, or both invalid) break on the smaller signature for an order-independent,
/// peer-stable result.
fn supersedes(candidate: &ControlOp, current: &ControlOp) -> bool {
    match (candidate.verify(), current.verify()) {
        (true, false) => true,
        (false, true) => false,
        _ => candidate.signature < current.signature,
    }
}

/// Kahn's algorithm with the smallest available id first. A missing parent
/// never enters the ready set, so its children and all their descendants
/// stay pending. The ordered map also keeps pending ids deterministic.
pub(super) fn topo_order(known: &BTreeMap<OpHash, &ControlOp>) -> (Vec<OpHash>, Vec<OpHash>) {
    let mut remaining = BTreeMap::new();
    let mut children: BTreeMap<OpHash, Vec<OpHash>> = BTreeMap::new();
    let mut ready = BTreeSet::new();
    for (&id, op) in known {
        if op.parents.is_empty() {
            ready.insert(id);
        } else {
            remaining.insert(id, op.parents.len());
            for &parent in &op.parents {
                children.entry(parent).or_default().push(id);
            }
        }
    }

    let mut order = Vec::with_capacity(known.len());
    while let Some(id) = ready.pop_first() {
        order.push(id);
        for child in children.remove(&id).unwrap_or_default() {
            if let Some(count) = remaining.get_mut(&child) {
                *count -= 1;
                if *count == 0 {
                    remaining.remove(&child);
                    ready.insert(child);
                }
            }
        }
    }
    (order, remaining.into_keys().collect())
}

/// Parents precede children, so each ancestor set builds on its parents.
pub(super) fn ancestry(
    order: &[OpHash],
    known: &BTreeMap<OpHash, &ControlOp>,
) -> BTreeMap<OpHash, BTreeSet<OpHash>> {
    let mut ancestry: BTreeMap<OpHash, BTreeSet<OpHash>> = BTreeMap::new();
    for id in order {
        let mut anc: BTreeSet<OpHash> = BTreeSet::new();
        for parent in &known[id].parents {
            anc.insert(*parent);
            anc.extend(ancestry[parent].iter().copied());
        }
        ancestry.insert(*id, anc);
    }
    ancestry
}
