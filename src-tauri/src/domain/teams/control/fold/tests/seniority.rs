use super::*;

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
    // struck, regardless of how the two ops' hashes happen to sort.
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
/// removal id (the ordering a hash-first tiebreak would let them win, and our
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
/// fixpoint, so the fold must break it deterministically by seniority, and, above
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

    // Three concurrent sibling removals off the same head, the odd cycle.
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
    // removed, no phantom `RemovedAuthor` for a member present in the result.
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
/// share a rank, so the removal tiebreak cannot fall back to seniority, it must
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
    // grind, proving identity, not the op id, decides.
    let (honest_sk, honest_pk, honest_id, attacker_sk, attacker_pk) = if a_id < b_id {
        (&a_sk, "age-a", &a_id, &b_sk, "age-b")
    } else {
        (&b_sk, "age-b", &b_id, &a_sk, "age-a")
    };

    // F admits A and B, both rank 2 (same sponsor).
    let g = genesis(&f_sk, &f_id, "age-f");
    let add_a = add(&f_sk, vec![g.id()], "age-a", &a_id, TeamRole::Admin);
    let add_b = add(&f_sk, vec![add_a.id()], "age-b", &b_id, TeamRole::Admin);
    let head = vec![add_b.id()];

    // Honest (identity-first) removes the attacker at the shared head.
    let honest_rm = remove(honest_sk, head.clone(), attacker_pk);
    // Attacker grinds a concurrent counter-removal whose op id sorts BELOW the
    // honest removal's, the ordering that would win under a hash-first tiebreak.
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
