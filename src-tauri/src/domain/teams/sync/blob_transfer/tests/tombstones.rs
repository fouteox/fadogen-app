use super::*;

#[tokio::test]
async fn a_tombstone_reaches_every_device_of_the_member_it_removes_and_no_one_else() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let removed = signer_of(&crypto::test_helpers::generate_secret_key());
    let published = PublishedBlobs::default();
    let blob_hash =
        published.insert_tombstone(&team, "tombstone", 3, removed.verifying_key().to_bytes());
    let server = BlobServer::new(published.clone(), db).with_secret_key(&secret);
    let (router, first_device, server_id) = serving(server).await;
    let second_device = another_device(&router).await;
    // A current member is not the member the tombstone removes...
    let refused = fetch(
        &first_device,
        &signer_of(&secret),
        server_id,
        &blob_hash,
        "tombstone".len(),
    )
    .await
    .unwrap_err();
    assert!(refused.to_string().contains("does not hold"), "{refused}");
    // ...while every device of the removed member signs with its identity and gets the
    // tombstone, however many of them already read it.
    assert_eq!(
        fetch(
            &first_device,
            &removed,
            server_id,
            &blob_hash,
            "tombstone".len()
        )
        .await
        .unwrap(),
        "tombstone"
    );
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            fetch(
                &second_device,
                &removed,
                server_id,
                &blob_hash,
                "tombstone".len()
            )
            .await
            .unwrap(),
            "tombstone"
        );
    }
    assert_eq!(published.pending_tombstones(&team).len(), 1);
    router.shutdown().await.unwrap();
}

#[test]
fn tombstones_outlive_the_recent_team_blobs_until_they_expire() {
    let published = PublishedBlobs::default();
    published.insert_tombstone("team", "tombstone", 2, [1u8; 32]);
    for index in 0..=PUBLISHED_CAPACITY {
        published.insert("team", &format!("blob {index}"));
    }
    assert_eq!(published.pending_tombstones("team").len(), 1);
    assert!(matches!(
        published.find(&crypto::sha256(b"tombstone")),
        Some(Servable::Tombstone { .. })
    ));
    published
        .0
        .lock()
        .prune_tombstones(Instant::now() + TOMBSTONE_RETENTION + Duration::from_secs(1));
    assert!(published.pending_tombstones("team").is_empty());
    assert!(published.find(&crypto::sha256(b"tombstone")).is_none());
}

#[test]
fn every_tombstone_within_its_retention_stays_servable() {
    let published = PublishedBlobs::default();
    let removals = 100;
    for removal in 0..removals {
        published.insert_tombstone("team", &format!("tombstone {removal}"), 2, [1u8; 32]);
    }
    assert_eq!(published.pending_tombstones("team").len(), removals);
    for removal in 0..removals {
        let digest = crypto::sha256(format!("tombstone {removal}").as_bytes());
        assert!(matches!(
            published.find(&digest),
            Some(Servable::Tombstone { .. })
        ));
    }
}

#[test]
fn tombstones_are_announced_again_in_the_order_they_were_held() {
    let published = PublishedBlobs::default();
    let recorded = Instant::now();
    // Removals held one after another, whatever expiry the clock gave them...
    for removal in 0..16u64 {
        published.hold_tombstone(
            "team",
            &format!("tombstone {removal}"),
            2,
            [1u8; 32],
            recorded + TOMBSTONE_RETENTION - Duration::from_secs(removal),
        );
    }
    // ...go out in that order, so that the latest removal takes the highest sequence.
    let announced: Vec<_> = published
        .pending_tombstones("team")
        .into_iter()
        .map(|tombstone| tombstone.blob_hash)
        .collect();
    let held_order: Vec<_> = (0..16)
        .map(|removal| crypto::sha256_hex(format!("tombstone {removal}").as_bytes()))
        .collect();
    assert_eq!(announced, held_order);
}

#[tokio::test]
async fn tombstones_keep_the_order_of_their_removals_across_a_restart_whatever_the_clock() {
    let (db, _secret, team, _) = shared_tests::setup().await;
    let recipient = crypto::verifying_key_to_base64(
        &signer_of(&crypto::test_helpers::generate_secret_key()).verifying_key(),
    );
    let now = chrono::Utc::now();
    // Removals recorded one after another while the wall clock steps back a minute before
    // each, so that every later removal reads an earlier expiry.
    let removals: Vec<_> = (0..16)
        .map(|removal| format!("removal {removal}"))
        .collect();
    for (steps_back, blob) in (0..).zip(&removals) {
        sqlx::query(
                "INSERT INTO team_tombstones (blob_hash, team_id, recipient, blob, version, expires_at) VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(crypto::sha256_hex(blob.as_bytes()))
            .bind(&team)
            .bind(&recipient)
            .bind(blob)
            .bind(2_i64)
            .bind(tombstone_expiry(now - chrono::Duration::minutes(steps_back)))
            .execute(&db)
            .await
            .unwrap();
    }
    // After a restart, the tombstones come back from the table...
    let published = PublishedBlobs::default();
    published.load_tombstones(&db).await.unwrap();
    let announced: Vec<_> = published
        .pending_tombstones(&team)
        .into_iter()
        .map(|tombstone| tombstone.blob_hash)
        .collect();
    // ...and go out in the order their removals recorded them.
    let recorded: Vec<_> = removals
        .iter()
        .map(|blob| crypto::sha256_hex(blob.as_bytes()))
        .collect();
    assert_eq!(announced, recorded);
}

#[tokio::test]
async fn loading_tombstones_after_a_later_one_was_held_keeps_the_order_of_removals() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), secret);
    let mut removed = Vec::new();
    for name in ["First", "Second"] {
        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_key = crypto::test_helpers::get_public_key(&member_secret);
        let identity = crypto::verifying_key_to_base64(&signer_of(&member_secret).verifying_key());
        teams
            .add_member(&team, &member_key, &identity, name, TeamRole::Member)
            .await
            .unwrap();
        removed.push(member_key);
    }
    for member_key in &removed {
        teams.remove_member(&team, member_key).await.unwrap();
    }
    let recorded = TeamRepository::new(db.clone())
        .pending_tombstones(&chrono::Utc::now().to_rfc3339())
        .await
        .unwrap();
    assert_eq!(recorded.len(), 2);
    // The later removal's tombstone is held before the recorded ones load, as when it is
    // published after the load at startup failed...
    let published = PublishedBlobs::default();
    let later = &recorded[1];
    published.insert_tombstone(
        &team,
        &later.blob,
        later.version as u64,
        crypto::verifying_key_from_base64(&later.recipient)
            .unwrap()
            .to_bytes(),
    );
    published.load_tombstones(&db).await.unwrap();
    // ...and they are still announced in the order the removals recorded them.
    let announced: Vec<_> = published
        .pending_tombstones(&team)
        .into_iter()
        .map(|tombstone| tombstone.blob_hash)
        .collect();
    let removals: Vec<_> = recorded
        .iter()
        .map(|row| crypto::sha256_hex(row.blob.as_bytes()))
        .collect();
    assert_eq!(announced, removals);
}

#[tokio::test]
async fn a_tombstone_held_after_the_records_were_read_goes_after_them() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), secret);
    let member_secret = crypto::test_helpers::generate_secret_key();
    let member_key = crypto::test_helpers::get_public_key(&member_secret);
    let identity = crypto::verifying_key_to_base64(&signer_of(&member_secret).verifying_key());
    teams
        .add_member(&team, &member_key, &identity, "Member", TeamRole::Member)
        .await
        .unwrap();
    teams.remove_member(&team, &member_key).await.unwrap();
    // A removal the load did not read the record of has published its tombstone already...
    let published = PublishedBlobs::default();
    let later = published.insert_tombstone(&team, "later removal", 9, [5; 32]);
    published.load_tombstones(&db).await.unwrap();
    // ...and it still goes out after the removal recorded before it.
    let announced: Vec<_> = published
        .pending_tombstones(&team)
        .into_iter()
        .map(|tombstone| tombstone.blob_hash)
        .collect();
    assert_eq!(announced.len(), 2);
    assert_eq!(announced[1], later);
}

#[tokio::test]
async fn loading_the_recorded_tombstones_again_adds_only_the_new_ones() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), secret);
    let member_secret = crypto::test_helpers::generate_secret_key();
    let member_key = crypto::test_helpers::get_public_key(&member_secret);
    let member_identity = crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(&member_secret)
            .unwrap()
            .verifying_key(),
    );
    teams
        .add_member(
            &team,
            &member_key,
            &member_identity,
            "Member",
            TeamRole::Member,
        )
        .await
        .unwrap();
    let published = PublishedBlobs::default();
    assert!(published.load_tombstones(&db).await.unwrap().is_empty());
    // A removal recorded after a load is served by the next one, which reports its team
    // once...
    teams.remove_member(&team, &member_key).await.unwrap();
    assert_eq!(
        published.load_tombstones(&db).await.unwrap(),
        std::slice::from_ref(&team)
    );
    // ...and a load that adds nothing reports no team.
    assert!(published.load_tombstones(&db).await.unwrap().is_empty());
    assert_eq!(published.pending_tombstones(&team).len(), 1);
}
