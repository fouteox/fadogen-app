use super::*;

/// A fetched blob that does not authenticate is not fetched again when its provider
/// announces it again under a higher sequence, since it would fail the same way.
#[tokio::test]
async fn a_blob_that_does_not_authenticate_is_not_fetched_again() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), secret.clone());
    let topic = teams.get_team(&team).await.unwrap().topic_id.unwrap();
    let (device, lookup) = replica(quiet(), &db, &secret).await;
    device
        .subscribe_team(&quiet(), &db, &team, &topic, &secret)
        .await
        .unwrap();
    // Two providers serve bytes that are no team blob, counting the fetches they answer.
    let mut providers = Vec::new();
    for bogus in [
        &["first bogus blob"][..],
        &["second bogus blob", "third bogus blob"],
    ] {
        let published = blob_transfer::PublishedBlobs::default();
        for blob in bogus {
            published.insert(&team, blob);
        }
        let fetches = Arc::new(AtomicUsize::new(0));
        let server = blob_transfer::BlobServer::new(published, second_device(&db, &team).await)
            .with_secret_key(&secret);
        let handler = Counting {
            inner: server,
            connections: fetches.clone(),
        };
        providers.push((blob_provider(handler, &[&lookup]).await, fetches));
    }
    let mut providers = providers.into_iter();
    let (first_provider, first_fetches) = providers.next().unwrap();
    let (second_provider, second_fetches) = providers.next().unwrap();
    let (peer, sender, _drain) = injector(&topic, &[&device], &[&lookup]).await;
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();
    async fn announce(
        sender: &GossipSender,
        team: &str,
        signer: &SigningKey,
        blob: &str,
        provider: &Router,
    ) {
        sender
            .broadcast(announcement_of_size(
                team,
                signer,
                1,
                &crypto::sha256_hex(blob.as_bytes()),
                blob.len(),
                provider.endpoint().id(),
            ))
            .await
            .unwrap();
    }

    // The lane of the announcer runs one fetch at a time, so the second bogus blob is
    // fetched once the first one is settled...
    announce(&sender, &team, &admin, "first bogus blob", &first_provider).await;
    eventually(
        Duration::from_secs(10),
        "the first bogus blob must be fetched",
        async || first_fetches.load(Ordering::Relaxed) == 1,
    )
    .await;
    announce(
        &sender,
        &team,
        &admin,
        "second bogus blob",
        &second_provider,
    )
    .await;
    eventually(
        Duration::from_secs(10),
        "the second bogus blob must be fetched",
        async || second_fetches.load(Ordering::Relaxed) == 1,
    )
    .await;
    // ...and the first one, announced again, would be fetched before the third one.
    announce(&sender, &team, &admin, "first bogus blob", &first_provider).await;
    announce(&sender, &team, &admin, "third bogus blob", &second_provider).await;
    eventually(
        Duration::from_secs(10),
        "the third bogus blob must be fetched",
        async || second_fetches.load(Ordering::Relaxed) == 2,
    )
    .await;
    assert_eq!(
        first_fetches.load(Ordering::Relaxed),
        1,
        "the first bogus blob must not be fetched again"
    );
    for router in [first_provider, second_provider, peer] {
        router.shutdown().await.unwrap();
    }
    device.stop().await.unwrap();
}

/// Holds each team blob connection until `open` grants it a permit, then answers through
/// `inner`, counting the connections it takes.
#[derive(Debug)]
struct Gated<H> {
    inner: H,
    open: Arc<tokio::sync::Semaphore>,
    connections: Arc<AtomicUsize>,
}

impl<H: ProtocolHandler> ProtocolHandler for Gated<H> {
    async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
        self.connections.fetch_add(1, Ordering::Relaxed);
        if let Ok(permit) = self.open.acquire().await {
            permit.forget();
        }
        self.inner.accept(connection).await
    }
}

/// A blob one provider delivered to no avail is not fetched from another provider whose
/// announcement of it was already waiting in the same lane.
#[tokio::test]
async fn a_blob_turned_away_is_not_fetched_from_a_provider_already_waiting() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), secret.clone());
    let topic = teams.get_team(&team).await.unwrap().topic_id.unwrap();
    let (device, lookup) = replica(quiet(), &db, &secret).await;
    device
        .subscribe_team(&quiet(), &db, &team, &topic, &secret)
        .await
        .unwrap();
    async fn serving(
        db: &SqlitePool,
        team: &str,
        secret: &str,
        blob: &str,
    ) -> blob_transfer::BlobServer {
        let published = blob_transfer::PublishedBlobs::default();
        published.insert(team, blob);
        blob_transfer::BlobServer::new(published, second_device(db, team).await)
            .with_secret_key(secret)
    }
    async fn announce(
        sender: &GossipSender,
        team: &str,
        signer: &SigningKey,
        blob: &str,
        provider: &Router,
    ) {
        sender
            .broadcast(announcement_of_size(
                team,
                signer,
                1,
                &crypto::sha256_hex(blob.as_bytes()),
                blob.len(),
                provider.endpoint().id(),
            ))
            .await
            .unwrap();
    }
    let bogus = "bogus blob";
    let open = Arc::new(tokio::sync::Semaphore::new(0));
    let [held_fetches, waiting_fetches, later_fetches, signal_fetches] =
        std::array::from_fn(|_| Arc::new(AtomicUsize::new(0)));
    let held = Gated {
        inner: serving(&db, &team, &secret, bogus).await,
        open: open.clone(),
        connections: held_fetches.clone(),
    };
    let held = blob_provider(held, &[&lookup]).await;
    let waiting = Counting {
        inner: serving(&db, &team, &secret, bogus).await,
        connections: waiting_fetches.clone(),
    };
    let waiting = blob_provider(waiting, &[&lookup]).await;
    let later = Counting {
        inner: serving(&db, &team, &secret, "later bogus blob").await,
        connections: later_fetches.clone(),
    };
    let later = blob_provider(later, &[&lookup]).await;
    let signal = Counting {
        inner: serving(&db, &team, &secret, "signal blob").await,
        connections: signal_fetches.clone(),
    };
    let signal = blob_provider(signal, &[&lookup]).await;
    let (peer, sender, _drain) = injector(&topic, &[&device], &[&lookup]).await;
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();
    let stranger = SigningKey::from_bytes(&[0x42; 32]);

    // One provider of the admin holds its answer while another one announces the same
    // blob, which waits behind it in the lane of the admin...
    announce(&sender, &team, &admin, bogus, &held).await;
    eventually(
        Duration::from_secs(10),
        "the holding provider must be asked",
        async || held_fetches.load(Ordering::Relaxed) == 1,
    )
    .await;
    announce(&sender, &team, &admin, bogus, &waiting).await;
    // ...as the fetch that an unknown identity announced next shows.
    announce(&sender, &team, &stranger, "signal blob", &signal).await;
    eventually(
        Duration::from_secs(10),
        "the announcement of the unknown identity must be fetched",
        async || signal_fetches.load(Ordering::Relaxed) == 1,
    )
    .await;
    // The held answer is delivered to no avail, and a third provider of the admin announces
    // another blob, which the waiting announcement would have preceded.
    open.add_permits(1);
    announce(&sender, &team, &admin, "later bogus blob", &later).await;
    eventually(
        Duration::from_secs(10),
        "the later blob must be fetched",
        async || later_fetches.load(Ordering::Relaxed) == 1,
    )
    .await;
    assert_eq!(
        waiting_fetches.load(Ordering::Relaxed),
        0,
        "the waiting announcement must never be fetched"
    );
    for router in [held, waiting, later, signal, peer] {
        router.shutdown().await.unwrap();
    }
    device.stop().await.unwrap();
}
