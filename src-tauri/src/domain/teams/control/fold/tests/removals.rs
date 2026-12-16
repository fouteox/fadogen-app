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
