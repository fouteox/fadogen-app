use super::*;

#[tokio::test]
async fn concurrent_requests_of_a_member_read_its_persisted_blob_once() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let (blob, blob_hash) = stored_blob(&db, &team).await;
    let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
    let server = BlobServer::new(PublishedBlobs::default(), db)
        .with_secret_key(&secret)
        .with_response_budget(64 * blob.len(), blob.len());
    let member = signer_of(&secret).verifying_key().to_bytes();
    // Requests of one member race for a blob this device no longer keeps in memory...
    let granted = tokio::join!(
        server.grant(&digest, blob.len(), member),
        server.grant(&digest, blob.len(), member),
        server.grant(&digest, blob.len(), member),
        server.grant(&digest, blob.len(), member),
    );
    let answered =
        [granted.0, granted.1, granted.2, granted.3].map(|grant| grant.expect("grant failed"));
    let replies: Vec<_> = answered.iter().filter_map(Option::as_deref).collect();
    assert_eq!(replies, [blob.as_str()]);
    // ...and only the one answered reads it from the database.
    assert_eq!(
        server.blob_loads.load(std::sync::atomic::Ordering::Relaxed),
        1
    );
}

#[test]
fn a_persisted_read_charges_the_window_before_it_loads() {
    let budget = parking_lot::Mutex::new(ResponseBudget::new(100, 100));
    let [first, second] = [[1; 32], [2; 32]];
    let read = PersistedRead::reserve(&budget, first, 100).expect("the window is unspent");
    // Another member's request sees the bytes of the read in flight as spent...
    assert!(PersistedRead::reserve(&budget, second, 100).is_none());
    // ...and they stay spent once that read ends unanswered, so that cancelling a read
    // cannot be repeated to hold the window at no cost.
    drop(read);
    assert!(PersistedRead::reserve(&budget, second, 100).is_none());
    assert_eq!(budget.lock().spent, 100);
}

#[test]
fn a_persisted_read_spends_its_signer_share_before_it_loads() {
    let budget = parking_lot::Mutex::new(ResponseBudget::new(1000, 100));
    let signer = [1; 32];
    let _read = PersistedRead::reserve(&budget, signer, 100).expect("the share is unspent");
    // A published blob this signer asks for meanwhile finds its share spent.
    assert!(!budget.lock().take(signer, 10));
}

#[tokio::test]
async fn a_persisted_read_in_flight_leaves_other_members_nothing_to_load() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let (blob, blob_hash) = stored_blob(&db, &team).await;
    let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
    let published = PublishedBlobs::default();
    let published_digest: Digest = hex::decode(published.insert(&team, "published"))
        .unwrap()
        .try_into()
        .unwrap();
    let server = BlobServer::new(published, db)
        .with_secret_key(&secret)
        .with_response_budget(blob.len(), blob.len());
    let member = signer_of(&secret).verifying_key().to_bytes();
    let loads = || server.blob_loads.load(std::sync::atomic::Ordering::Relaxed);
    // Another member's read of a blob that fills the window is in flight...
    let read = PersistedRead::reserve(&server.budget, [7; 32], blob.len()).unwrap();
    // ...so this member's request loads nothing, and a published blob goes unanswered too.
    let persisted = server.grant(&digest, blob.len(), member).await.unwrap();
    assert!(persisted.is_none());
    let cached = server
        .grant(&published_digest, "published".len(), member)
        .await
        .unwrap();
    assert!(cached.is_none());
    assert_eq!(loads(), 0);
    drop(read);
    // The next window answers the member with a single load.
    server.budget.lock().started -= RESPONSE_WINDOW;
    assert_eq!(
        server
            .grant(&digest, blob.len(), member)
            .await
            .unwrap()
            .as_deref(),
        Some(blob.as_str())
    );
    assert_eq!(loads(), 1);
}

#[tokio::test]
async fn a_refused_request_reads_no_persisted_blob() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let (blob, blob_hash) = stored_blob(&db, &team).await;
    let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
    let server = BlobServer::new(PublishedBlobs::default(), db)
        .with_secret_key(&secret)
        .with_response_budget(64 * blob.len(), blob.len());
    let loads = || server.blob_loads.load(std::sync::atomic::Ordering::Relaxed);
    // A valid signature from a key the team does not know reads nothing from disk...
    let outsider = outsider(9).verifying_key().to_bytes();
    assert!(
        server
            .grant(&digest, blob.len(), outsider)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(loads(), 0);
    // ...a member reads the blob once...
    let member = signer_of(&secret).verifying_key().to_bytes();
    assert_eq!(
        server
            .grant(&digest, blob.len(), member)
            .await
            .unwrap()
            .as_deref(),
        Some(blob.as_str())
    );
    assert_eq!(loads(), 1);
    // ...and once its share is spent, its next request reads nothing either.
    assert!(
        server
            .grant(&digest, blob.len(), member)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(loads(), 1);
}

#[tokio::test]
async fn concurrent_requests_read_a_changed_copy_for_its_members_once() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let (blob, blob_hash) = stored_blob(&db, &team).await;
    let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
    let server = BlobServer::new(PublishedBlobs::default(), db)
        .with_secret_key(&secret)
        .with_response_budget(64 * blob.len(), blob.len());
    // Keys the team does not know race for a blob this device has just stored...
    let [first, second, third, fourth] =
        [1, 2, 3, 4].map(|seed| outsider(seed).verifying_key().to_bytes());
    let granted = tokio::join!(
        server.grant(&digest, blob.len(), first),
        server.grant(&digest, blob.len(), second),
        server.grant(&digest, blob.len(), third),
        server.grant(&digest, blob.len(), fourth),
    );
    assert!(
        [granted.0, granted.1, granted.2, granted.3]
            .into_iter()
            .all(|grant| matches!(grant, Ok(None)))
    );
    // ...and only one of them reads the stored copy to learn its members.
    assert_eq!(
        server
            .member_reads
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
}

#[tokio::test]
async fn a_copy_this_device_cannot_decrypt_is_not_read_for_its_members() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let (blob, blob_hash) = stored_blob(&db, &team).await;
    sqlx::query("UPDATE teams SET trusted_genesis_hash = NULL WHERE id = ?")
        .bind(&team)
        .execute(&db)
        .await
        .unwrap();
    let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
    let server = BlobServer::new(PublishedBlobs::default(), db)
        .with_secret_key(&secret)
        .with_response_budget(64 * blob.len(), blob.len());
    let member = signer_of(&secret).verifying_key().to_bytes();
    // A team without its anchor admits no one, request after request...
    for _ in 0..2 {
        assert!(
            server
                .grant(&digest, blob.len(), member)
                .await
                .unwrap()
                .is_none()
        );
    }
    // ...without its stored copy ever being read.
    assert_eq!(
        server
            .member_reads
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}
