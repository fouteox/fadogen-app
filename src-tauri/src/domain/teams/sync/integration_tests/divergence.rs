use super::*;

/// A device that loses an unmergeable divergence while holding a removal the winner lacks
/// re-signs that removal onto the winner's snapshot, so that the winner applies it even
/// if it never fetches the device's former blob. Here the device answers no fetch until
/// it has announced its current blob again, which ends the winner's wait for any older
/// announcement of that device.
#[tokio::test]
async fn an_unmergeable_loser_carries_its_removal_to_the_winner() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), secret.clone());
    let removed_by_loser = crypto::test_helpers::generate_secret_key();
    let removed_by_winner = crypto::test_helpers::generate_secret_key();
    for member in [&removed_by_loser, &removed_by_winner] {
        add_member(&teams, &team, member, TeamRole::Member).await;
    }
    let winner_db = second_device(&db, &team).await;
    let winner_teams = TeamService::with_key(winner_db.clone(), secret.clone());
    // Each side removes another plain member, which rotates no key and leaves both
    // generations equal...
    winner_teams
        .remove_member(&team, &public_key_of(&removed_by_winner))
        .await
        .unwrap();
    teams
        .remove_member(&team, &public_key_of(&removed_by_loser))
        .await
        .unwrap();
    // ...the winner then signs a higher version...
    for change in 0..5 {
        winner_teams
            .mutate_as_admin(&team, move |payload, _| {
                payload.description = Some(format!("Winner {change}"));
                Ok(())
            })
            .await
            .unwrap();
    }
    // ...while the loser runs far ahead and compacts its history.
    let removed = teams.get_team_payload(&team).await.unwrap();
    let signing_key =
        crypto::signing_key_from_base64(removed.require_signing_key().unwrap()).unwrap();
    let mut ahead = removed.snapshot.clone();
    for change in 0..400 {
        let mut payload = crdt::hydrate(&ahead).unwrap();
        payload.description = Some(format!("Ahead {change}"));
        ahead = crdt::apply_onto(&ahead, &payload).unwrap();
    }
    let compacted = envelope::create_team_blob(
        &removed.payload.members,
        &crdt::compact(&ahead).unwrap(),
        &envelope::BlobAuthority {
            signing_key: &signing_key,
            control_log: &removed.control_log,
            version: removed.version + 1,
        },
    )
    .unwrap();
    TeamRepository::new(db.clone())
        .update_blob(&team, &compacted)
        .await
        .unwrap();

    let available = Arc::new(AtomicBool::new(false));
    let refused = Arc::new(AtomicUsize::new(0));
    let (loser, loser_lookup) = replica_serving(quiet(), &db, &secret, |server| Unavailable {
        inner: server,
        available: available.clone(),
        refused: refused.clone(),
    })
    .await;
    let (winner, winner_lookup) = replica(quiet(), &winner_db, &secret).await;
    introduce(
        &team,
        [
            (&loser, &db, &loser_lookup),
            (&winner, &winner_db, &winner_lookup),
        ],
    )
    .await;
    let topic = teams.get_team(&team).await.unwrap().topic_id.unwrap();
    loser
        .subscribe_team(&quiet(), &db, &team, &topic, &secret)
        .await
        .unwrap();
    winner
        .subscribe_team(&quiet(), &winner_db, &team, &topic, &secret)
        .await
        .unwrap();
    let (observer, _sender, announced, _recorder) =
        announcement_observer(&topic, &[&loser, &winner], &[&loser_lookup, &winner_lookup]).await;

    // The winner announces its blob, which the loser reconciles...
    let winner_blob = stored(&winner_db, &team).await.unwrap();
    let winner_version = winner_teams.get_team_payload(&team).await.unwrap().version;
    winner
        .broadcast_blob(&team, &winner_blob, winner_version, &secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the loser must reconcile the winner's blob",
        async || stored(&db, &team).await.as_deref() != Some(compacted.as_str()),
    )
    .await;
    // ...the winner fails to fetch what the loser announced then...
    eventually(
        Duration::from_secs(10),
        "the winner must try to fetch from the loser",
        async || refused.load(Ordering::Relaxed) >= 1,
    )
    .await;
    // ...and the loser announces its current blob again before answering.
    let current = stored(&db, &team).await.unwrap();
    let current_version = teams.get_team_payload(&team).await.unwrap().version;
    loser
        .broadcast_blob(&team, &current, current_version, &secret)
        .await
        .unwrap();
    let current_hash = crypto::sha256_hex(current.as_bytes());
    eventually(
        Duration::from_secs(10),
        "the announcement of the current blob must spread",
        async || {
            announced
                .lock()
                .unwrap()
                .iter()
                .filter(|digest| **digest == current_hash)
                .count()
                >= 2
        },
    )
    .await;
    available.store(true, Ordering::Relaxed);

    let removed_pk = public_key_of(&removed_by_loser);
    eventually(
        Duration::from_secs(20),
        "the winner must apply the removal only the loser held",
        async || {
            !winner_teams
                .get_team_payload(&team)
                .await
                .unwrap()
                .payload
                .members
                .iter()
                .any(|member| member.public_key == removed_pk)
        },
    )
    .await;
    observer.shutdown().await.unwrap();
    loser.stop().await.unwrap();
    winner.stop().await.unwrap();
}
