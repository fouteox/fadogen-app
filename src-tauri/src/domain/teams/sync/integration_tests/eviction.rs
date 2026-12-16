use super::*;

/// A removed member's device that stays connected gets its tombstone even though the
/// admin's device refused its first fetches, without any neighbor connecting again.
#[tokio::test]
async fn a_tombstone_first_refused_arrives_later_without_neighbor_up() {
    let (a_db, admin_secret, team, _) = shared_tests::setup().await;
    let a_teams = TeamService::with_key(a_db.clone(), admin_secret.clone());
    let member_secret = crypto::test_helpers::generate_secret_key();
    add_member(&a_teams, &team, &member_secret, TeamRole::Member).await;
    let b_db = second_device(&a_db, &team).await;
    let available = Arc::new(AtomicBool::new(true));
    let refused = Arc::new(AtomicUsize::new(0));
    let (a, a_lookup) = replica_serving(quiet(), &a_db, &admin_secret, |server| Unavailable {
        inner: server,
        available: available.clone(),
        refused: refused.clone(),
    })
    .await;
    let (b_emitter, b_events) = recording();
    let (b, b_lookup) = replica(b_emitter.clone(), &b_db, &member_secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    let topic = a_teams.get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&quiet(), &a_db, &team, &topic, &admin_secret)
        .await
        .unwrap();
    b.subscribe_team(&b_emitter, &b_db, &team, &topic, &member_secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the member's device must connect",
        async || emitted(&b_events, events::TEAM_PEER_CONNECTED),
    )
    .await;

    // The admin's device stops answering, then removes the member...
    available.store(false, Ordering::Relaxed);
    let removal = a_teams
        .remove_member(&team, &public_key_of(&member_secret))
        .await
        .unwrap();
    a.broadcast_blob(&team, &removal.blob.0, removal.blob.1, &admin_secret)
        .await
        .unwrap();
    let (tombstone, version) = removal.tombstone.unwrap();
    a.publish_tombstone(
        &team,
        &tombstone,
        version,
        &removal.removed_signing_identity,
        &admin_secret,
    )
    .await
    .unwrap();
    // ...refuses the member's fetches of both announcements, and answers again.
    eventually(
        Duration::from_secs(10),
        "the member's device must try both fetches",
        async || refused.load(Ordering::Relaxed) >= 2,
    )
    .await;
    available.store(true, Ordering::Relaxed);
    eventually(
        Duration::from_secs(20),
        "the tombstone must arrive once the admin's device answers again",
        async || emitted(&b_events, events::TEAM_EVICTED),
    )
    .await;
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

/// A member removed by an admin its stale copy does not know still authenticates its
/// eviction: announcements from an unknown identity are fetched, never refused.
#[tokio::test]
async fn a_tombstone_from_an_admin_added_after_the_last_sync_still_evicts() {
    let (a_db, admin_secret, team, _) = shared_tests::setup().await;
    let a_teams = TeamService::with_key(a_db.clone(), admin_secret.clone());
    let member_secret = crypto::test_helpers::generate_secret_key();
    add_member(&a_teams, &team, &member_secret, TeamRole::Member).await;
    // The member's device syncs, then stays away while another admin joins...
    let m_db = second_device(&a_db, &team).await;
    let second_admin_secret = crypto::test_helpers::generate_secret_key();
    add_member(&a_teams, &team, &second_admin_secret, TeamRole::Admin).await;
    let s_db = second_device(&a_db, &team).await;
    let (s, s_lookup) = replica(quiet(), &s_db, &second_admin_secret).await;
    let (m_emitter, m_events) = recording();
    let (m, m_lookup) = replica(m_emitter.clone(), &m_db, &member_secret).await;
    introduce(&team, [(&s, &s_db, &s_lookup), (&m, &m_db, &m_lookup)]).await;
    let topic = a_teams.get_team(&team).await.unwrap().topic_id.unwrap();
    s.subscribe_team(&quiet(), &s_db, &team, &topic, &second_admin_secret)
        .await
        .unwrap();
    // ...and removes it.
    let removal = TeamService::with_key(s_db.clone(), second_admin_secret.clone())
        .remove_member(&team, &public_key_of(&member_secret))
        .await
        .unwrap();
    s.broadcast_blob(&team, &removal.blob.0, removal.blob.1, &second_admin_secret)
        .await
        .unwrap();
    let (tombstone, version) = removal.tombstone.unwrap();
    s.publish_tombstone(
        &team,
        &tombstone,
        version,
        &removal.removed_signing_identity,
        &second_admin_secret,
    )
    .await
    .unwrap();

    m.subscribe_team(&m_emitter, &m_db, &team, &topic, &member_secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(20),
        "a tombstone from an admin the stale copy does not know must still evict",
        async || emitted(&m_events, events::TEAM_EVICTED),
    )
    .await;
    s.stop().await.unwrap();
    m.stop().await.unwrap();
}

/// A removed member's device that fails to record its eviction fetches the tombstone
/// again once it can, without any neighbor connecting again.
#[tokio::test]
async fn a_tombstone_whose_reconciliation_fails_is_fetched_again() {
    let (a_db, admin_secret, team, _) = shared_tests::setup().await;
    let a_teams = TeamService::with_key(a_db.clone(), admin_secret.clone());
    let member_secret = crypto::test_helpers::generate_secret_key();
    add_member(&a_teams, &team, &member_secret, TeamRole::Member).await;
    let b_db = second_device(&a_db, &team).await;
    let (a, a_lookup) = replica(quiet(), &a_db, &admin_secret).await;
    let (b_emitter, b_events) = recording();
    let (b, b_lookup) = replica(b_emitter.clone(), &b_db, &member_secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    let topic = a_teams.get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&quiet(), &a_db, &team, &topic, &admin_secret)
        .await
        .unwrap();
    b.subscribe_team(&b_emitter, &b_db, &team, &topic, &member_secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the member's device must connect",
        async || emitted(&b_events, events::TEAM_PEER_CONNECTED),
    )
    .await;

    // The member's device writes down each attempt to record its eviction, then refuses
    // it: RAISE(FAIL) keeps what the statement wrote before failing...
    for statement in [
        "CREATE TABLE eviction_attempts (attempt INTEGER PRIMARY KEY)",
        "CREATE TRIGGER refuse_eviction BEFORE UPDATE OF evicted_at ON teams \
         WHEN NEW.evicted_at IS NOT NULL \
         BEGIN INSERT INTO eviction_attempts (attempt) VALUES (NULL); \
         SELECT RAISE(FAIL, 'eviction refused'); END",
    ] {
        sqlx::query(statement).execute(&b_db).await.unwrap();
    }
    let removal = a_teams
        .remove_member(&team, &public_key_of(&member_secret))
        .await
        .unwrap();
    a.broadcast_blob(&team, &removal.blob.0, removal.blob.1, &admin_secret)
        .await
        .unwrap();
    let (tombstone, version) = removal.tombstone.unwrap();
    a.publish_tombstone(
        &team,
        &tombstone,
        version,
        &removal.removed_signing_identity,
        &admin_secret,
    )
    .await
    .unwrap();
    // ...so the tombstone was fetched and its eviction refused once it shows there...
    eventually(
        Duration::from_secs(10),
        "the member's device must fail to record its eviction",
        async || {
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM eviction_attempts")
                .fetch_one(&b_db)
                .await
                .unwrap()
                > 0
        },
    )
    .await;
    // ...and the eviction can be recorded from now on.
    sqlx::query("DROP TRIGGER refuse_eviction")
        .execute(&b_db)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(20),
        "the tombstone must be fetched again once the eviction can be recorded",
        async || {
            TeamRepository::new(b_db.clone())
                .get_by_id(&team)
                .await
                .unwrap()
                .evicted_at
                .is_some()
        },
    )
    .await;
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

/// A device that restarts after removing a member still serves and announces the
/// tombstone, so that the device of that member applies its eviction once it connects.
#[tokio::test]
async fn a_tombstone_outlives_a_restart_of_the_removing_device() {
    let (a_db, admin_secret, team, _) = shared_tests::setup().await;
    let a_teams = TeamService::with_key(a_db.clone(), admin_secret.clone());
    let member_secret = crypto::test_helpers::generate_secret_key();
    add_member(&a_teams, &team, &member_secret, TeamRole::Member).await;
    let b_db = second_device(&a_db, &team).await;
    let topic = a_teams.get_team(&team).await.unwrap().topic_id.unwrap();
    // The admin's device removes the member while the member's device is away...
    let (a, _) = replica(quiet(), &a_db, &admin_secret).await;
    a.subscribe_team(&quiet(), &a_db, &team, &topic, &admin_secret)
        .await
        .unwrap();
    let removal = a_teams
        .remove_member(&team, &public_key_of(&member_secret))
        .await
        .unwrap();
    a.broadcast_blob(&team, &removal.blob.0, removal.blob.1, &admin_secret)
        .await
        .unwrap();
    let (tombstone, version) = removal.tombstone.unwrap();
    a.publish_tombstone(
        &team,
        &tombstone,
        version,
        &removal.removed_signing_identity,
        &admin_secret,
    )
    .await
    .unwrap();
    // ...then restarts before that device connects.
    a.stop().await.unwrap();
    let (a, a_lookup) = replica(quiet(), &a_db, &admin_secret).await;
    let (b_emitter, b_events) = recording();
    let (b, b_lookup) = replica(b_emitter.clone(), &b_db, &member_secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    a.subscribe_team(&quiet(), &a_db, &team, &topic, &admin_secret)
        .await
        .unwrap();
    b.subscribe_team(&b_emitter, &b_db, &team, &topic, &member_secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(20),
        "the member's device must apply its eviction",
        async || emitted(&b_events, events::TEAM_EVICTED),
    )
    .await;
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}
