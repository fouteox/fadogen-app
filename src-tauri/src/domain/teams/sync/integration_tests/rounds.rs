use super::*;

/// Publishing a tombstone waits for the turn of its team, which a round announcing the older
/// tombstones again holds, and never for the turn of another team.
#[tokio::test]
async fn a_tombstone_publication_waits_for_the_turn_of_its_team_only() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let topic = TeamService::with_key(db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    let (device, _lookup) = replica(quiet(), &db, &secret).await;
    device
        .subscribe_team(&quiet(), &db, &team, &topic, &secret)
        .await
        .unwrap();
    let recipient = crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(&crypto::test_helpers::generate_secret_key())
            .unwrap()
            .verifying_key(),
    );
    // The turn of another team leaves the publication free...
    let other_turn = device
        .announcement_sequence
        .tombstone_turn("another team")
        .await;
    tokio::time::timeout(
        Duration::from_secs(5),
        device.publish_tombstone(&team, "first tombstone", 2, &recipient, &secret),
    )
    .await
    .expect("the turn of another team must not hold the publication")
    .unwrap();
    drop(other_turn);
    // ...while the turn of its own team holds it until released.
    let turn = device.announcement_sequence.tombstone_turn(&team).await;
    let publication = device.publish_tombstone(&team, "second tombstone", 2, &recipient, &secret);
    tokio::pin!(publication);
    assert!(
        tokio::time::timeout(Duration::from_millis(300), &mut publication)
            .await
            .is_err(),
        "the publication must wait for the turn of its team"
    );
    drop(turn);
    publication.await.unwrap();
    device.stop().await.unwrap();
}

/// A round whose broadcasts fail still draws a sequence for every tombstone, and a round
/// that cannot draw a sequence returns an error.
#[tokio::test]
async fn a_failed_broadcast_does_not_end_the_tombstone_round() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let topic = TeamService::with_key(db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    // Far above the clock, so that each drawn sequence is the last one plus one.
    let base = 1_000_000_000_000_000u64;
    crate::domain::settings::repository::set_announcement_sequence(&db, base)
        .await
        .unwrap();
    let (device, _lookup) = replica(quiet(), &db, &secret).await;
    device
        .subscribe_team(&quiet(), &db, &team, &topic, &secret)
        .await
        .unwrap();
    let recipient = crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(&crypto::test_helpers::generate_secret_key())
            .unwrap()
            .verifying_key(),
    );
    for tombstone in ["first", "second", "third"] {
        device
            .publish_tombstone(&team, tombstone, 2, &recipient, &secret)
            .await
            .unwrap();
    }
    let sender = device.team_sender(&team).await.unwrap();
    let signer = TeamService::signing_keypair_from_secret(&secret).unwrap();
    device.gossip.shutdown().await.unwrap();
    let before = crate::domain::settings::repository::get_announcement_sequence(&db)
        .await
        .unwrap();
    assert_eq!(before, base + 3);
    let announcer = device.announcer(&team, &sender, &signer);
    assert!(announcer.announce_tombstones().await.is_err());
    let after = crate::domain::settings::repository::get_announcement_sequence(&db)
        .await
        .unwrap();
    assert_eq!(
        after - before,
        3,
        "every tombstone of the round must be tried"
    );
    db.close().await;
    assert!(announcer.announce_tombstones().await.is_err());
}

/// A round with pending tombstones waits for the turn of its team, while a team without
/// tombstones returns at once even when its turn is held.
#[tokio::test]
async fn a_tombstone_round_waits_for_the_turn_of_its_team() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let topic = TeamService::with_key(db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    let (device, _lookup) = replica(quiet(), &db, &secret).await;
    device
        .subscribe_team(&quiet(), &db, &team, &topic, &secret)
        .await
        .unwrap();
    let recipient = crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(&crypto::test_helpers::generate_secret_key())
            .unwrap()
            .verifying_key(),
    );
    device
        .publish_tombstone(&team, "pending", 2, &recipient, &secret)
        .await
        .unwrap();
    let sender = device.team_sender(&team).await.unwrap();
    let signer = TeamService::signing_keypair_from_secret(&secret).unwrap();
    let announcer = device.announcer(&team, &sender, &signer);
    let turn = device.announcement_sequence.tombstone_turn(&team).await;
    let round = announcer.announce_tombstones();
    tokio::pin!(round);
    assert!(
        tokio::time::timeout(Duration::from_millis(300), &mut round)
            .await
            .is_err()
    );
    drop(turn);
    round.await.unwrap();
    let _held = device
        .announcement_sequence
        .tombstone_turn("empty team")
        .await;
    let empty = device.announcer("empty team", &sender, &signer);
    tokio::time::timeout(Duration::from_secs(5), empty.announce_tombstones())
        .await
        .expect("a team without tombstones takes no turn")
        .unwrap();
    device.stop().await.unwrap();
}

/// A tombstone round never holds the listener: while one waits for the turn of its team,
/// the device still takes the announcements of its neighbors, and the round runs once the
/// turn is free.
#[tokio::test]
async fn a_waiting_tombstone_round_leaves_the_listener_free() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let b_db = second_device(&a_db, &team).await;
    let (a_emitter, a_events) = recording();
    let (a, a_lookup) = replica(a_emitter.clone(), &a_db, &secret).await;
    let (b, b_lookup) = replica(quiet(), &b_db, &secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    let topic = TeamService::with_key(a_db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    a.subscribe_team(&a_emitter, &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    let recipient = identity_of(&crypto::test_helpers::generate_secret_key());
    a.publish_tombstone(&team, "pending", 2, &recipient, &secret)
        .await
        .unwrap();
    // The turn of the team is held, so the round the next neighbor starts waits...
    let turn = a.announcement_sequence.tombstone_turn(&team).await;
    b.subscribe_team(&quiet(), &b_db, &team, &topic, &secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the second device must connect",
        async || emitted(&a_events, events::TEAM_PEER_CONNECTED),
    )
    .await;
    // ...yet the listener still takes the change the other device announces.
    change(&b, &b_db, &team, &secret).await;
    let a_teams = TeamService::with_key(a_db.clone(), secret.clone());
    eventually(
        Duration::from_secs(10),
        "the change must be applied while the round waits",
        async || {
            a_teams
                .get_team_payload(&team)
                .await
                .unwrap()
                .payload
                .description
                .as_deref()
                == Some("Changed")
        },
    )
    .await;
    let before = crate::domain::settings::repository::get_announcement_sequence(&a_db)
        .await
        .unwrap();
    drop(turn);
    eventually(
        Duration::from_secs(10),
        "the round must run once the turn is free",
        async || {
            crate::domain::settings::repository::get_announcement_sequence(&a_db)
                .await
                .unwrap()
                > before
        },
    )
    .await;
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}
