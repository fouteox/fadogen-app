use super::*;

/// PARITY with the data plane. A control log built to mirror a team's member set
/// folds to exactly that member set/roles, the invariant the write path maintains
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

    // Founder admin authors every membership op (the only admin at first).
    let g = genesis(&f_sk, &f_id, "age-f");
    let a1 = add(&f_sk, vec![g.id()], "age-m1", &m1_id, TeamRole::Member);
    let a2 = add(&f_sk, vec![a1.id()], "age-m2", &m2_id, TeamRole::Admin);

    let r = resolve(&[g, a1, a2]);
    assert_parity(&r.state, &members);
}

/// DETERMINISM, the fold depends only on the SET of ops. A shuffled input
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

/// NON-ADMIN op rejected in its causal context, the C2 property and the core of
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

    // Founder self-adds but as a mere member, also not a valid genesis.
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
