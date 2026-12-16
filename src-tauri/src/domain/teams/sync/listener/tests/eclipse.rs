use super::*;

/// [`fork_authority`] verdicts: same-branch views are `Aligned`; a view whose
/// key loses the unioned fold is `RemoteStale`/`LocalSuperseded` depending on
/// the side; two views that both lose fail closed as `Unresolved`.
#[test]
fn fork_authority_classifies_the_control_plane_fork() {
    let fx = eclipse_fixture(TeamRole::Member);
    let view =
        |blob: &str| envelope::decrypt_team_blob(blob, &fx.victim_secret, &fx.anchor).unwrap();
    let v1 = view(&fx.blob_v1);
    let legit = view(&fx.legit_blob);

    assert_eq!(fork_authority(&v1, &v1), ForkAuthority::Aligned);
    assert_eq!(
        fork_authority(&v1, &legit),
        ForkAuthority::LocalSuperseded,
        "a peer that missed the rotation converges onto the rotated branch"
    );
    assert_eq!(
        fork_authority(&legit, &v1),
        ForkAuthority::RemoteStale,
        "a stale frame is never adopted over the rotated branch"
    );

    // Neither side signing with the union's key fails closed.
    let mut junk_a = view(&fx.blob_v1);
    junk_a.team_verifying_key = "junk-a".to_string();
    let mut junk_b = view(&fx.blob_v1);
    junk_b.team_verifying_key = "junk-b".to_string();
    assert_eq!(fork_authority(&junk_a, &junk_b), ForkAuthority::Unresolved);
}

/// THE #4 (eclipse / anti-rollback) regression test, C1, reframed from the
/// retired standalone-decrypt `eclipse_4` test (§2: a never-informed peer CANNOT
/// reject the forged branch; what must hold is RECOVERY). A victim eclipsed onto
/// the removed founder's forged branch, upon receiving the survivor's branch,
/// re-converges onto it: remove-wins invalidates the attacker's post-removal ops,
/// the re-injected admin and his accomplice disappear, the data key is the
/// survivor's, and once recovered, no replay or extension of the forged branch
/// is ever adopted again. The capture is transient, not permanent.
#[test]
fn eclipse_recovery_reconverges_onto_the_survivors_branch() {
    let fx = eclipse_fixture(TeamRole::Member);
    let view =
        |blob: &str| envelope::decrypt_team_blob(blob, &fx.victim_secret, &fx.anchor).unwrap();

    // §2, the inherent window: the forged same-genesis blob decrypts and
    // verifies standalone for the never-informed victim, and the gate lets the
    // victim follow the only branch it knows.
    let v1 = view(&fx.blob_v1);
    let evil = view(&fx.evil_blob);
    assert_ne!(evil.team_verifying_key, fx.vk2_b64);
    assert_eq!(
        fork_authority(&v1, &evil),
        ForkAuthority::LocalSuperseded,
        "the eclipse window is open, the victim transiently adopts the forgery"
    );

    // RECOVERY (§7): the survivor's branch arrives; the union folds with
    // remove-wins, the forged branch loses, and the victim converges onto the
    // legit branch (a non-admin adopts it verbatim).
    let legit = view(&fx.legit_blob);
    assert_eq!(
        fork_authority(&evil, &legit),
        ForkAuthority::LocalSuperseded,
        "the eclipsed victim re-converges onto the survivor's branch"
    );

    // Once recovered, the victim holds the removal proof: neither a replay of
    // the forged blob nor a freshly-extended forged branch is ever adopted.
    assert_eq!(
        fork_authority(&legit, &evil),
        ForkAuthority::RemoteStale,
        "re-pushing the forged blob can no longer re-capture the victim"
    );
    let evil_extended = view(&fx.evil_blob_extended);
    assert_eq!(
        fork_authority(&legit, &evil_extended),
        ForkAuthority::RemoteStale,
        "extending the forged branch does not help the attacker either"
    );

    // The converged authority: the survivor's key, no re-injected admin, no
    // accomplice.
    let union = control::fold::union(&evil.control_log, &legit.control_log);
    let resolution = control::fold::resolve(&union);
    assert_eq!(resolution.state.data_key(), Some(fx.vk2_b64.as_str()));
    let a1_pk = crypto::test_helpers::get_public_key(&fx.a1_secret);
    let acc_pk = crypto::test_helpers::get_public_key(&fx.acc_secret);
    assert!(resolution.state.member(&a1_pk).is_none(), "attacker gone");
    assert!(
        resolution.state.member(&acc_pk).is_none(),
        "accomplice gone"
    );
}

/// An eclipsed ADMIN recovers through the signed merge: [`build_merged_blob`]
/// unions the two logs, signs with the surviving branch's key, and, because the
/// data-plane member list drives the age RECIPIENTS, must align that list with
/// the folded authority: the removed founder and his forged accomplice are
/// excluded from the merged blob and can no longer decrypt it.
#[test]
fn recovering_admin_merge_excludes_the_forged_members() {
    let fx = eclipse_fixture(TeamRole::Admin);
    let view =
        |blob: &str| envelope::decrypt_team_blob(blob, &fx.victim_secret, &fx.anchor).unwrap();

    let local = view(&fx.evil_blob);
    assert!(
        local.team_signing_key.is_some(),
        "the eclipsed admin holds the forged branch's key: realism check"
    );
    let remote = view(&fx.legit_blob);

    let (merged_blob, _v) = build_merged_blob(&local, &remote)
        .unwrap()
        .expect("the two branches merge losslessly");
    let merged = view(&merged_blob);

    assert_eq!(
        merged.team_verifying_key, fx.vk2_b64,
        "the merge signs with the surviving branch's key"
    );
    let a1_pk = crypto::test_helpers::get_public_key(&fx.a1_secret);
    let acc_pk = crypto::test_helpers::get_public_key(&fx.acc_secret);
    assert!(
        !merged.payload.members.iter().any(|m| m.public_key == a1_pk),
        "the re-injected admin is not in the merged member list"
    );
    assert!(
        !merged
            .payload
            .members
            .iter()
            .any(|m| m.public_key == acc_pk),
        "the forged accomplice is not in the merged member list"
    );
    assert!(
        envelope::decrypt_team_blob(&merged_blob, &fx.a1_secret, &fx.anchor).is_err(),
        "the removed admin is no longer an age recipient of the merged blob"
    );
    assert!(
        envelope::decrypt_team_blob(&merged_blob, &fx.acc_secret, &fx.anchor).is_err(),
        "neither is the accomplice"
    );
}
