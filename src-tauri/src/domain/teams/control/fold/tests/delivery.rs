use super::*;

/// MISSING PARENTS, an op whose parent was never delivered is buffered as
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

#[test]
fn a_valid_pending_twin_survives_corruption_in_either_delivery_order() {
    let (founder, identity) = identity(1);
    let root = genesis(&founder, &identity, "age-founder");
    let valid = rotate(&founder, vec![root.id()], "new-key");
    let mut corrupt = valid.clone();
    corrupt.signature.clear();

    for pair in [[&valid, &corrupt], [&corrupt, &valid]] {
        let ops = pair.map(Clone::clone);
        let pending = resolve(&ops);
        assert_eq!(pending.pending, [valid.id()]);
        assert!(pending.applied.is_empty());
        assert!(pending.rejected.is_empty());
        assert_eq!(pending.state.data_key(), None);

        let complete = resolve(&union(&ops, std::slice::from_ref(&root)));
        assert_eq!(complete.applied, [root.id(), valid.id()]);
        assert!(complete.pending.is_empty());
        assert!(complete.rejected.is_empty());
        assert_eq!(complete.state.data_key(), Some("new-key"));
    }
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

    // No valid variant of this op is ever added, only two corrupted copies.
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

    // Same content (hence same id), empty signature, invalid and lex-smallest.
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

/// ATTRIBUTION (C4, §10 #3): every folded op is attributable to the identity that
/// authored it, `applied` ids map back to ops whose `author` is the acting admin.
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
