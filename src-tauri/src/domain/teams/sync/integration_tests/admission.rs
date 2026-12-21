use super::*;

/// A team blob larger than peers fetch is refused before anything is announced, so the
/// caller learns that the change stays on this device instead of a broadcast no peer
/// can apply.
#[tokio::test]
async fn a_team_blob_beyond_what_peers_fetch_is_refused_before_announcing() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let emitter = quiet();
    let (device, _lookup) = replica(emitter.clone(), &db, &secret).await;
    let topic = TeamService::with_key(db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    device
        .subscribe_team(&emitter, &db, &team, &topic, &secret)
        .await
        .unwrap();
    let oversized = "x".repeat(protocol::MAX_TEAM_BLOB_BYTES + 1);
    let refusal = device
        .broadcast_blob(&team, &oversized, 2, &secret)
        .await
        .expect_err("no peer could ever fetch this blob");
    assert!(refusal.to_string().contains("peers fetch"), "{refusal}");
    device.stop().await.unwrap();
}

/// An announcement whose signature does not verify, or that was signed for another team,
/// opens no connection, while a genuine one sent with them does.
#[tokio::test]
async fn a_forged_or_other_team_announcement_opens_no_connection() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let devices = Devices::subscribed(a_db, &secret, &team).await;
    let recording = RecordingProvider::default();
    let provider = devices.provider(recording.clone()).await;
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();
    let provider_id = provider.endpoint().id();
    let forged = crypto::sha256_hex(b"forged");
    let other_team = crypto::sha256_hex(b"other team");
    let genuine = crypto::sha256_hex(b"genuine");
    for message in [
        forged_announcement(&team, &admin, &forged, provider_id),
        announcement("another team", &admin, 1_000, &other_team, provider_id),
        announcement(&team, &admin, 1_000, &genuine, provider_id),
    ] {
        devices.sender.broadcast(message).await.unwrap();
    }
    eventually(
        Duration::from_secs(10),
        "the genuine announcement must be fetched",
        async || recording.requested().contains(&genuine),
    )
    .await;
    // A fetch of either of the other two would have started by then.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let requested = recording.requested();
    assert!(!requested.contains(&forged), "{requested:?}");
    assert!(!requested.contains(&other_team), "{requested:?}");
    provider.shutdown().await.unwrap();
    devices.stop().await;
}

/// An announcement of a blob larger than peers fetch opens no connection, while a later one
/// within that bound does.
#[tokio::test]
async fn an_announcement_larger_than_peers_fetch_opens_no_connection() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let devices = Devices::subscribed(a_db, &secret, &team).await;
    let recording = RecordingProvider::default();
    let provider = devices.provider(recording.clone()).await;
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();
    let provider_id = provider.endpoint().id();
    let oversized = crypto::sha256_hex(b"oversized");
    let within = crypto::sha256_hex(b"within the bound");
    let too_large = protocol::MAX_TEAM_BLOB_BYTES + 1;
    devices
        .sender
        .broadcast(announcement_of_size(
            &team,
            &admin,
            1_000,
            &oversized,
            too_large,
            provider_id,
        ))
        .await
        .unwrap();
    // A fetch of the oversized blob would have reached the provider by then.
    tokio::time::sleep(Duration::from_secs(1)).await;
    devices
        .sender
        .broadcast(announcement(&team, &admin, 1_001, &within, provider_id))
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the announcement within the bound must be fetched",
        async || recording.requested().contains(&within),
    )
    .await;
    let requested = recording.requested();
    assert!(!requested.contains(&oversized), "{requested:?}");
    provider.shutdown().await.unwrap();
    devices.stop().await;
}

/// An announcement that understates the size of a genuine blob, from a key the team does not
/// know and naming an honest provider, makes that provider send nothing, however often the
/// device tries the fetch again.
#[tokio::test]
async fn an_undersized_announcement_makes_the_provider_send_nothing() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let elsewhere = second_device(&a_db, &team).await;
    let ((), (blob, version)) = TeamService::with_key(elsewhere, secret.clone())
        .mutate_as_admin(&team, |payload, _| {
            payload.name = "Changed elsewhere".into();
            Ok(())
        })
        .await
        .unwrap();
    let (device, lookup) = replica(quiet(), &a_db, &secret).await;
    let published = blob_transfer::PublishedBlobs::default();
    published.insert(&team, &blob);
    let server = Arc::new(
        blob_transfer::BlobServer::new(published, second_device(&a_db, &team).await)
            .with_secret_key(&secret),
    );
    let connections = Arc::new(AtomicUsize::new(0));
    let handler = Counting {
        inner: Arc::clone(&server),
        connections: connections.clone(),
    };
    let provider = blob_provider(handler, &[&lookup]).await;
    let topic = TeamService::with_key(a_db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    device
        .subscribe_team(&quiet(), &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    let (peer, sender, _drain) = injector(&topic, &[&device], &[&lookup]).await;
    let stranger = SigningKey::from_bytes(&[0x42; 32]);
    sender
        .broadcast(announcement_of_size(
            &team,
            &stranger,
            version,
            &crypto::sha256_hex(blob.as_bytes()),
            blob.len() - 1,
            provider.endpoint().id(),
        ))
        .await
        .unwrap();
    // The device tries the fetch, then tries it again...
    eventually(
        Duration::from_secs(10),
        "the device must try the fetch again",
        async || connections.load(Ordering::Relaxed) >= 2,
    )
    .await;
    // ...and the provider never answered with the blob.
    assert_eq!(server.answered_bytes(), 0);
    for router in [provider, peer] {
        router.shutdown().await.unwrap();
    }
    device.stop().await.unwrap();
}
