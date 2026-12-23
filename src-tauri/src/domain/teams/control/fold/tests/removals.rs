use super::*;

/// REMOVE-WINS (§5.3), the P2.4 core. A removed admin (A1) forks the DAG at the
/// pre-removal head and authors sibling ops there (admit an accomplice as admin,
/// rotate the data key through them). The survivor's branch removes A1 and rotates
/// to VK-NEW. The fold of the UNION must invalidate every op authored by A1
/// concurrently with its removal, and, by cascade, the accomplice's ops, so the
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

    // Shared prefix: A2 founds, adds A1 as admin.
    let g = genesis(&a2_sk, &a2_id, "age-a2");
    let add_a1 = add(&a2_sk, vec![g.id()], "age-a1", &a1_id, TeamRole::Admin);
    let head = vec![add_a1.id()];

    // Survivor branch (A2): remove A1, rotate to VK-NEW.
    let rm_a1 = remove(&a2_sk, head.clone(), "age-a1");
    let rot_new = rotate(&a2_sk, vec![rm_a1.id()], "VK-NEW");

    // Attacker branch (A1, concurrent with its own removal): admit an accomplice
    // as admin; the accomplice rotates the data key. Grind the accomplice key so
    // (a) the accomplice admission sorts before the removal and (b) the accomplice
    // rotation sorts after the survivor's rotation, the worst-case ordering.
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
        add_a1,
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
        "the survivor's rotation is the data key: the forged one is invalidated"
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

/// CASCADE at depth ≥2 (#9): a removed admin's concurrent admission of an
/// accomplice, who in turn admits a sub-accomplice, must ALL fall, the remove-wins
/// strike cascades through the causal re-evaluation, not just one hop. A single-pass
/// invalidation would leave the depth-2 op standing.
#[test]
fn remove_wins_cascade_reaches_depth_two() {
    let (a1_sk, a1_id) = identity(1);
    let (a2_sk, a2_id) = identity(2);
    let (acc_sk, acc_id) = identity(3);
    let (sub_sk, sub_id) = identity(4);

    let g = genesis(&a2_sk, &a2_id, "age-a2");
    let add_a1 = add(&a2_sk, vec![g.id()], "age-a1", &a1_id, TeamRole::Admin);
    let head = vec![add_a1.id()];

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
        add_a1,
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
/// both would leave zero admins, the application-time last-admin guard rejects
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
/// admin; A2 then rotates the data key, the removal is in the rotation's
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

/// The state after the founder ended `b`'s admin rights with `revocation` and rotated
/// the data key, while B, from the head before, admitted an admin of their own and
/// rotated the key too.
fn founder_revokes_b_while_b_acts_from_the_old_head(revocation: ControlOpKind) -> ControlState {
    let (f_sk, f_id) = identity(1);
    let (b_sk, b_id) = identity(2);
    let (_, x_id) = identity(3);

    let g = genesis(&f_sk, &f_id, "age-f");
    let add_b = add(&f_sk, vec![g.id()], "age-b", &b_id, TeamRole::Admin);
    let head = vec![add_b.id()];

    let revoke_b = ControlOp::signed(revocation, head.clone(), &f_sk);
    let rot_f = rotate(&f_sk, vec![revoke_b.id()], "VK-FOUNDER");

    let rm_f = remove(&b_sk, head.clone(), "age-f");
    let add_x = add(&b_sk, head, "age-x", &x_id, TeamRole::Admin);
    // Deep enough to sort after the founder's rotation, which would let it stand.
    let rot_1 = rotate(&b_sk, vec![rm_f.id(), add_x.id()], "VK-B-1");
    let rot_b = rotate(&b_sk, vec![rot_1.id()], "VK-B-2");

    resolve(&[g, add_b, revoke_b, rot_f, rm_f, add_x, rot_1, rot_b]).state
}

/// However an admin's rights end, removal or demotion, what they sign from a head that
/// had not seen it falls.
#[test]
fn every_way_to_end_an_admin_role_invalidates_their_concurrent_ops() {
    let (_, b_id) = identity(2);
    for (revocation, left) in [
        (
            ControlOpKind::RemoveMember {
                public_key: "age-b".into(),
            },
            None,
        ),
        (
            ControlOpKind::ChangeRole {
                public_key: "age-b".into(),
                role: TeamRole::Member,
            },
            Some(TeamRole::Member),
        ),
        (
            ControlOpKind::AddMember {
                public_key: "age-b".into(),
                signing_identity: b_id,
                role: TeamRole::Member,
            },
            Some(TeamRole::Member),
        ),
    ] {
        let state = founder_revokes_b_while_b_acts_from_the_old_head(revocation.clone());
        let role = |pk: &str| state.member(pk).map(|m| m.role);
        assert_eq!(
            (role("age-f"), role("age-b"), role("age-x")),
            (Some(TeamRole::Admin), left, None),
            "(founder, revoked admin, their accomplice) after {revocation:?}"
        );
        assert_eq!(state.data_key(), Some("VK-FOUNDER"), "after {revocation:?}");
    }
}

/// A role change that ends no admin role is not a revocation: it strikes nothing, so a
/// concurrent promotion and what the promoted admin did since stand.
#[test]
fn restating_a_plain_member_role_strikes_nothing() {
    let (f_sk, f_id) = identity(1);
    let (m_sk, m_id) = identity(2);
    let g = genesis(&f_sk, &f_id, "age-f");
    let add_m = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Member);
    let head = vec![add_m.id()];
    let restated = demote(&f_sk, head.clone(), "age-m");
    let promoted = add(&f_sk, head, "age-m", &m_id, TeamRole::Admin);
    let rot = rotate(&m_sk, vec![promoted.id()], "VK-M");

    let r = resolve(&[g, add_m, restated, promoted, rot.clone()]);
    assert!(r.applied.contains(&rot.id()));
}

/// A present member's key keeps the identity it was admitted under, and an identity
/// belongs to one key: changing either goes through a removal.
#[test]
fn a_present_member_is_never_bound_to_another_identity() {
    let (f_sk, f_id) = identity(1);
    let (m_sk, m_id) = identity(2);
    let (_, z_id) = identity(3);
    let g = genesis(&f_sk, &f_id, "age-f");
    let add_m = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Admin);
    let head = vec![add_m.id()];

    let other_identity = add(&m_sk, head.clone(), "age-m", &z_id, TeamRole::Admin);
    let founders_identity = add(&m_sk, head.clone(), "age-z", &f_id, TeamRole::Member);
    let r = resolve(&[
        g.clone(),
        add_m.clone(),
        other_identity.clone(),
        founders_identity.clone(),
    ]);
    for op in [&other_identity, &founders_identity] {
        assert!(is_rejected(&r, op, RejectReason::IdentityConflict));
    }
    assert_eq!(r.state.member("age-m").unwrap().signing_identity, m_id);

    // Once removed, the key may come back under a new identity.
    let rm_m = remove(&f_sk, head, "age-m");
    let back = add(&f_sk, vec![rm_m.id()], "age-m", &z_id, TeamRole::Member);
    let state = resolve(&[g, add_m, rm_m, back]).state;
    assert_eq!(state.member("age-m").unwrap().signing_identity, z_id);
}

/// A removal reaches every identity the member's key was ever admitted under, not only
/// the one it carries now.
#[test]
fn a_removal_reaches_the_earlier_identities_of_a_key() {
    let (f_sk, f_id) = identity(1);
    let (m_sk, m_id) = identity(2);
    let (_, z_id) = identity(3);
    let (_, c_id) = identity(4);
    let g = genesis(&f_sk, &f_id, "age-f");
    let add_m = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Admin);
    // Two admissions of one key the fold cannot order causally.
    let again = add(&f_sk, vec![g.id()], "age-m", &z_id, TeamRole::Admin);
    let rm_m = remove(&f_sk, vec![add_m.id(), again.id()], "age-m");
    let add_c = add(&m_sk, vec![add_m.id()], "age-c", &c_id, TeamRole::Admin);

    let r = resolve(&[g, add_m, again, rm_m, add_c.clone()]);
    assert!(is_rejected(&r, &add_c, RejectReason::RemovedAuthor));
    assert_eq!(r.state.member_count(), 1);
}

/// An admin who left cannot keep ending the role of admins junior to them.
#[test]
fn a_departure_settles_before_the_other_revocations_of_its_author() {
    let (f_sk, f_id) = identity(1);
    let (m_sk, m_id) = identity(2);
    let (_, c_id) = identity(3);
    let g = genesis(&f_sk, &f_id, "age-f");
    let add_m = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Admin);
    for i in 0..16 {
        let c = format!("age-c-{i}");
        let add_c = add(&m_sk, vec![add_m.id()], &c, &c_id, TeamRole::Admin);
        let leave = remove(&m_sk, vec![add_c.id()], "age-m");
        let rm_c = remove(&m_sk, vec![add_c.id()], &c);
        let r = resolve(&[g.clone(), add_m.clone(), add_c, leave, rm_c]);
        assert!(r.state.member("age-m").is_none(), "history {i}");
        assert!(r.state.member(&c).is_some(), "history {i}");
    }
}

/// What a revoked admin signs falls even when it only becomes valid along the way: here
/// after their own departure, once the founder's demotion has struck that departure.
#[test]
fn ops_a_strike_makes_valid_are_struck_too() {
    let (f_sk, f_id) = identity(1);
    let (m_sk, m_id) = identity(2);
    let (_, x_id) = identity(3);
    let g = genesis(&f_sk, &f_id, "age-f");
    let add_m = add(&f_sk, vec![g.id()], "age-m", &m_id, TeamRole::Admin);
    let head = vec![add_m.id()];
    let demoted = demote(&f_sk, head.clone(), "age-m");
    let left = remove(&m_sk, head, "age-m");
    let add_x = add(&m_sk, vec![left.id()], "age-x", &x_id, TeamRole::Admin);

    let r = resolve(&[g, add_m, demoted, left.clone(), add_x.clone()]);
    for op in [&left, &add_x] {
        assert!(is_rejected(&r, op, RejectReason::RemovedAuthor));
    }
    assert_eq!(r.state.member("age-m").unwrap().role, TeamRole::Member);
    assert!(r.state.member("age-x").is_none());
}

/// The founder's revocation of an admin is final. Over random histories where four admins
/// admit, demote, remove and rotate, once the founder has ended the role of one of them
/// and built on it, no op that admin signs from any earlier point changes anything.
#[test]
fn nothing_a_revoked_admin_signs_from_the_past_undoes_the_founders_revocation() {
    let mut rng = fastrand::Rng::with_seed(7);
    let people: Vec<_> = (1..=5)
        .map(|seed| {
            let (sk, id) = identity(seed);
            (sk, id, format!("age-{seed}"))
        })
        .collect();
    let founder = &people[0].0;
    let random_op = |rng: &mut fastrand::Rng, author: usize, parents: Vec<OpHash>| {
        let (sk, _, own_key) = &people[author];
        let (_, id, key) = &people[rng.usize(..people.len())];
        match rng.u8(..8) {
            0..=2 => add(sk, parents, key, id, TeamRole::Admin),
            // The author's own key under someone else's identity.
            3 => add(sk, parents, own_key, id, TeamRole::Admin),
            4 | 5 => remove(sk, parents, key),
            6 => demote(sk, parents, key),
            _ => rotate(sk, parents, &format!("VK-{}", rng.u32(..))),
        }
    };

    // The ops are signed here, so their signatures are left out of what is folded.
    let resolve =
        |ops: &[ControlOp]| fold_verified(&ops.iter().map(|op| (op.id(), op)).collect()).state;
    let mut revoked = 0;
    for history in 0..100 {
        let mut ops = vec![genesis(founder, &people[0].1, &people[0].2)];
        for (_, id, key) in &people[1..3] {
            ops.push(add(founder, heads(&ops), key, id, TeamRole::Admin));
        }
        for _ in 0..12 {
            let parents = if rng.bool() {
                heads(&ops)
            } else {
                vec![ops[rng.usize(..ops.len())].id()]
            };
            let author = rng.usize(1..people.len());
            ops.push(random_op(&mut rng, author, parents));
        }

        // The founder ends the role of an admin its view lists, then rotates the key.
        let state = resolve(&ops);
        let Some(target) = (1..people.len()).find(|i| state.is_admin(&people[*i].1) && rng.bool())
        else {
            continue;
        };
        let key = state
            .members()
            .find(|m| m.signing_identity == people[target].1)
            .unwrap()
            .public_key
            .clone();
        let past: Vec<OpHash> = ops.iter().map(ControlOp::id).collect();
        let revoke = if rng.bool() { remove } else { demote };
        ops.push(revoke(founder, heads(&ops), &key));
        ops.push(rotate(founder, heads(&ops), "VK-FOUNDER"));
        let settled = resolve(&ops);
        assert!(!settled.is_admin(&people[target].1), "history {history}");
        assert_eq!(settled.data_key(), Some("VK-FOUNDER"), "history {history}");

        // The revoked admin forks from the past, and extends their own fork.
        let mut fork = past;
        for _ in 0..8 {
            let parent = fork[rng.usize(..fork.len())];
            let op = random_op(&mut rng, target, vec![parent]);
            fork.push(op.id());
            ops.push(op);
        }
        assert_eq!(resolve(&ops), settled, "history {history}");
        revoked += 1;
    }
    assert!(revoked > 40, "only {revoked} histories revoked an admin");
}
