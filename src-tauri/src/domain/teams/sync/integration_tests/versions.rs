use super::*;

/// Two devices of one admin change the team apart from each other and announce different
/// blobs at the same version: every device counts its versions on its own, so a third
/// device fetches both and merges them.
#[tokio::test]
async fn concurrent_versions_from_two_devices_of_a_member_are_both_fetched() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let first_db = second_device(&a_db, &team).await;
    let second_db = second_device(&a_db, &team).await;
    let ((), first) = TeamService::with_key(first_db.clone(), secret.clone())
        .mutate_as_admin(&team, |payload, _| {
            payload.description = Some("From the first device".into());
            Ok(())
        })
        .await
        .unwrap();
    let ((), second) = TeamService::with_key(second_db.clone(), secret.clone())
        .mutate_as_admin(&team, |payload, _| {
            payload.name = "Renamed on the second device".into();
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(first.1, second.1, "both devices sealed the same version");

    // Neither device listens to the topic, so none merges the other's blob on its own.
    let (device, lookup) = replica(quiet(), &a_db, &secret).await;
    let serving = |db: &SqlitePool| {
        blob_transfer::BlobServer::new(blob_transfer::PublishedBlobs::default(), db.clone())
            .with_secret_key(&secret)
    };
    let first_provider = blob_provider(serving(&first_db), &[&lookup]).await;
    let second_provider = blob_provider(serving(&second_db), &[&lookup]).await;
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
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();
    for ((blob, version), provider) in [(&first, &first_provider), (&second, &second_provider)] {
        sender
            .broadcast(announcement_of_size(
                &team,
                &admin,
                *version,
                &crypto::sha256_hex(blob.as_bytes()),
                blob.len(),
                provider.endpoint().id(),
            ))
            .await
            .unwrap();
    }
    eventually(
        Duration::from_secs(15),
        "the device must fetch both blobs of the same version and merge them",
        async || {
            let merged = TeamService::with_key(a_db.clone(), secret.clone())
                .get_team(&team)
                .await
                .unwrap();
            merged.description.as_deref() == Some("From the first device")
                && merged.name == "Renamed on the second device"
        },
    )
    .await;
    for router in [first_provider, second_provider, peer] {
        router.shutdown().await.unwrap();
    }
    device.stop().await.unwrap();
}

/// A provider whose blob went back to a lower version, as when a device adopts the branch
/// of the survivors, still has its next announcement fetched by a device that fetched its
/// higher version.
#[tokio::test]
async fn a_provider_whose_version_went_back_is_fetched_again() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    // One branch runs six versions ahead of the common base...
    let ahead_db = second_device(&a_db, &team).await;
    let mut ahead = (String::new(), 0);
    for change in 0..6 {
        let ((), sealed) = TeamService::with_key(ahead_db.clone(), secret.clone())
            .mutate_as_admin(&team, move |payload, _| {
                payload.description = Some(format!("Ahead {change}"));
                Ok(())
            })
            .await
            .unwrap();
        ahead = sealed;
    }
    // ...and the branch the provider adopts next runs one version ahead of it.
    let behind_db = second_device(&a_db, &team).await;
    let ((), behind) = TeamService::with_key(behind_db, secret.clone())
        .mutate_as_admin(&team, |payload, _| {
            payload.name = "Renamed on the adopted branch".into();
            Ok(())
        })
        .await
        .unwrap();
    assert!(behind.1 < ahead.1);

    let (device, lookup) = replica(quiet(), &a_db, &secret).await;
    let published = blob_transfer::PublishedBlobs::default();
    published.insert(&team, &ahead.0);
    published.insert(&team, &behind.0);
    let server = blob_transfer::BlobServer::new(published, second_device(&a_db, &team).await)
        .with_secret_key(&secret);
    let provider = blob_provider(server, &[&lookup]).await;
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
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();

    sender
        .broadcast(announcement_of_size(
            &team,
            &admin,
            ahead.1,
            &crypto::sha256_hex(ahead.0.as_bytes()),
            ahead.0.len(),
            provider.endpoint().id(),
        ))
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the device must apply the blob ahead",
        async || stored(&a_db, &team).await.as_deref() == Some(ahead.0.as_str()),
    )
    .await;
    sender
        .broadcast(announcement_of_size(
            &team,
            &admin,
            behind.1,
            &crypto::sha256_hex(behind.0.as_bytes()),
            behind.0.len(),
            provider.endpoint().id(),
        ))
        .await
        .unwrap();
    eventually(
        Duration::from_secs(15),
        "the provider's announcement below the version fetched from it must be fetched",
        async || {
            TeamService::with_key(a_db.clone(), secret.clone())
                .get_team(&team)
                .await
                .unwrap()
                .name
                == "Renamed on the adopted branch"
        },
    )
    .await;
    for router in [provider, peer] {
        router.shutdown().await.unwrap();
    }
    device.stop().await.unwrap();
}

/// An announcement that names a genuine blob under a version the blob does not sign, from a
/// key the team does not know, never keeps the correct announcement of that blob by the
/// admin from being applied.
#[tokio::test]
async fn a_misversioned_announcement_leaves_the_genuine_blob_to_its_admin() {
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
    // One provider holds the genuine blob, and another one a blob the same key announces next.
    let signal_blob = "signal blob";
    let mut providers = Vec::new();
    for served in [blob.as_str(), signal_blob] {
        let published = blob_transfer::PublishedBlobs::default();
        published.insert(&team, served);
        let fetches = Arc::new(AtomicUsize::new(0));
        let server = blob_transfer::BlobServer::new(published, second_device(&a_db, &team).await)
            .with_secret_key(&secret);
        let handler = Counting {
            inner: server,
            connections: fetches.clone(),
        };
        providers.push((blob_provider(handler, &[&lookup]).await, fetches));
    }
    let mut providers = providers.into_iter();
    let (holder, holder_fetches) = providers.next().unwrap();
    let (signal, signal_fetches) = providers.next().unwrap();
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
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();
    let stranger = SigningKey::from_bytes(&[0x42; 32]);
    let blob_hash = crypto::sha256_hex(blob.as_bytes());

    // A key the team does not know names the genuine blob under a version it does not
    // sign...
    sender
        .broadcast(announcement_of_size(
            &team,
            &stranger,
            version + 7,
            &blob_hash,
            blob.len(),
            holder.endpoint().id(),
        ))
        .await
        .unwrap();
    // ...and the shared lane, which runs one fetch at a time, fetches the next blob of that
    // key once it settled the genuine one.
    sender
        .broadcast(announcement_of_size(
            &team,
            &stranger,
            1,
            &crypto::sha256_hex(signal_blob.as_bytes()),
            signal_blob.len(),
            signal.endpoint().id(),
        ))
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the next blob of the unknown key must be fetched",
        async || signal_fetches.load(Ordering::Relaxed) == 1,
    )
    .await;
    assert_eq!(holder_fetches.load(Ordering::Relaxed), 1);
    // The correct announcement of the admin is then applied.
    sender
        .broadcast(announcement_of_size(
            &team,
            &admin,
            version,
            &blob_hash,
            blob.len(),
            holder.endpoint().id(),
        ))
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the correct announcement of the admin must be applied",
        async || stored(&a_db, &team).await.as_deref() == Some(blob.as_str()),
    )
    .await;
    for router in [holder, signal, peer] {
        router.shutdown().await.unwrap();
    }
    device.stop().await.unwrap();
}
