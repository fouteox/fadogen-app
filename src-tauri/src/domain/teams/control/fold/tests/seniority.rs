use super::*;

/// MUTUAL concurrent removals resolve to the founder's: a junior admin has no authority
/// to end a senior's role, so their removal never takes effect, whichever side the ops
/// arrive from and however their hashes sort.
#[test]
fn a_junior_admin_cannot_revoke_a_senior_one() {
    let (a1_sk, a1_id) = identity(1);
    let (a2_sk, a2_id) = identity(2);

    let g = genesis(&a1_sk, &a1_id, "age-a1");
    let add_a2 = add(&a1_sk, vec![g.id()], "age-a2", &a2_id, TeamRole::Admin);
    let head = vec![add_a2.id()];

    let rm_a2 = remove(&a1_sk, head.clone(), "age-a2");
    let rm_a1 = remove(&a2_sk, head.clone(), "age-a1");
    let demote_a1 = demote(&a2_sk, head.clone(), "age-a1");
    let readd_a1 = add(&a2_sk, head, "age-a1", &a1_id, TeamRole::Member);

    // Alone, none of the junior's ops ends the founder's role...
    for op in [&rm_a1, &demote_a1, &readd_a1] {
        let r = resolve(&[g.clone(), add_a2.clone(), op.clone()]);
        assert!(is_rejected(&r, op, RejectReason::NotSenior));
        assert_eq!(r.state.member("age-a1").unwrap().role, TeamRole::Admin);
    }

    // ...and the founder's removal stands against it, symmetrically across peers.
    let forward = resolve(&[g.clone(), add_a2.clone(), rm_a2.clone(), rm_a1.clone()]);
    let backward = resolve(&[rm_a1, rm_a2.clone(), add_a2, g]);
    assert_eq!(forward.state, backward.state);
    assert_eq!(forward.applied, backward.applied);
    assert!(forward.applied.contains(&rm_a2.id()));
    assert!(forward.state.member("age-a1").is_some());
    assert!(forward.state.member("age-a2").is_none());
}

/// Two admins the same sponsor admitted are equals: neither can end the other's role,
/// and the founder arbitrates. An admin admitted by one of them is junior to both.
#[test]
fn equals_cannot_revoke_each_other_and_a_senior_arbitrates() {
    let (f_sk, f_id) = identity(1);
    let (a_sk, a_id) = identity(2);
    let (b_sk, b_id) = identity(3);
    let (_, x_id) = identity(4);

    let g = genesis(&f_sk, &f_id, "age-f");
    let add_a = add(&f_sk, vec![g.id()], "age-a", &a_id, TeamRole::Admin);
    let add_b = add(&f_sk, vec![add_a.id()], "age-b", &b_id, TeamRole::Admin);
    let add_x = add(&a_sk, vec![add_b.id()], "age-x", &x_id, TeamRole::Admin);
    let head = vec![add_x.id()];
    let prefix = [g, add_a, add_b, add_x];
    let with = |op: &ControlOp| resolve(&[&prefix[..], std::slice::from_ref(op)].concat());

    for op in [
        remove(&a_sk, head.clone(), "age-b"),
        remove(&b_sk, head.clone(), "age-a"),
        demote(&a_sk, head.clone(), "age-b"),
        demote(&b_sk, head.clone(), "age-a"),
    ] {
        let r = with(&op);
        assert!(is_rejected(&r, &op, RejectReason::NotSenior));
        assert_eq!(r.state.member_count(), 4);
    }
    for (op, gone) in [
        (remove(&f_sk, head.clone(), "age-b"), "age-b"),
        (remove(&b_sk, head, "age-x"), "age-x"),
    ] {
        let r = with(&op);
        assert!(r.applied.contains(&op.id()));
        assert!(r.state.member(gone).is_none());
    }
}

/// Among several admissions the most senior sponsor sets the rank, in whatever order they
/// come: a junior admin admitting an equal again does not get to revoke them, and an
/// admin the founder admits again stands level with those the founder admitted before.
#[test]
fn the_most_senior_sponsor_sets_the_rank() {
    let (f_sk, f_id) = identity(1);
    let (a_sk, a_id) = identity(2);
    let (_, x_id) = identity(3);
    let g = genesis(&f_sk, &f_id, "age-f");
    let add_a = add(&f_sk, vec![g.id()], "age-a", &a_id, TeamRole::Admin);
    let mut orders = BTreeSet::new();
    for i in 0..16 {
        let base = rotate(&f_sk, vec![add_a.id()], &format!("VK-{i}"));
        let by_f = add(&f_sk, vec![base.id()], "age-x", &x_id, TeamRole::Admin);
        let by_a = add(&a_sk, vec![base.id()], "age-x", &x_id, TeamRole::Admin);
        orders.insert(by_f.id() < by_a.id());
        let rm_x = remove(&a_sk, vec![by_f.id(), by_a.id()], "age-x");
        let r = resolve(&[
            g.clone(),
            add_a.clone(),
            base,
            by_f,
            by_a.clone(),
            rm_x.clone(),
        ]);
        assert!(is_rejected(&r, &rm_x, RejectReason::NotSenior));
    }
    assert_eq!(orders.len(), 2, "both orders are covered");
}

/// Revocations settle from the most senior author down: the founder's removal of B
/// strikes B's own concurrent removal of X, whatever the hashes, so X stays and what X
/// did meanwhile stands. An op reported `RemovedAuthor` has an author who is really gone.
#[test]
fn a_struck_revocation_spares_its_target() {
    let (f_sk, f_id) = identity(1);
    let (b_sk, b_id) = identity(2);
    let (x_sk, x_id) = identity(3);

    let g = genesis(&f_sk, &f_id, "age-f");
    let add_b = add(&f_sk, vec![g.id()], "age-b", &b_id, TeamRole::Admin);
    let add_x = add(&b_sk, vec![add_b.id()], "age-x", &x_id, TeamRole::Admin);
    let prefix = vec![g, add_b, add_x.clone()];
    for i in 0..16 {
        let base = rotate(&f_sk, vec![add_x.id()], &format!("VK-{i}"));
        let head = vec![base.id()];
        let rm_b = remove(&f_sk, head.clone(), "age-b");
        let rm_x = remove(&b_sk, head.clone(), "age-x");
        let rot_x = rotate(&x_sk, head, "VK-X");
        let mut ops = prefix.clone();
        ops.extend([base, rm_b, rm_x.clone(), rot_x.clone()]);

        let r = resolve(&ops);
        assert!(is_rejected(&r, &rm_x, RejectReason::RemovedAuthor));
        assert!(r.state.member("age-b").is_none());
        assert!(r.state.member("age-x").is_some());
        assert!(r.applied.contains(&rot_x.id()));
    }
}
