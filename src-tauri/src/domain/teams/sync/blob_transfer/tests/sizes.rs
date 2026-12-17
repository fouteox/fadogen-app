use super::*;

async fn assert_short_request_refused(
    server: &Arc<BlobServer>,
    signer: &SigningKey,
    blob_hash: &str,
    len: usize,
) {
    let (router, client, server_id) = serving(Arc::clone(server)).await;
    let answer = fetch(&client, signer, server_id, blob_hash, len - 1).await;
    router.shutdown().await.unwrap();
    let loads = server.blob_loads.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!((server.answered_bytes(), loads), (0, 0));
    assert!(
        matches!(&answer, Err(TeamError::Sync(message)) if message.contains("does not hold")),
        "{answer:?}"
    );
}

#[tokio::test]
async fn a_published_blob_under_a_wrong_size_is_refused_without_charge() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let published = PublishedBlobs::default();
    let blob_hash = published.insert(&team, "published");
    let server = Arc::new(BlobServer::new(published, db).with_secret_key(&secret));
    assert_short_request_refused(&server, &signer_of(&secret), &blob_hash, "published".len()).await;
}

#[tokio::test]
async fn a_tombstone_under_a_wrong_size_is_refused_without_charge() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let removed = signer_of(&crypto::test_helpers::generate_secret_key());
    let published = PublishedBlobs::default();
    let blob_hash =
        published.insert_tombstone(&team, "tombstone", 3, removed.verifying_key().to_bytes());
    let server = Arc::new(BlobServer::new(published, db).with_secret_key(&secret));
    assert_short_request_refused(&server, &removed, &blob_hash, "tombstone".len()).await;
}

#[tokio::test]
async fn a_refused_request_is_closed_promptly_although_its_peer_keeps_the_connection() {
    let (db, secret, _, _) = shared_tests::setup().await;
    let server = BlobServer::new(PublishedBlobs::default(), db).with_secret_key(&secret);
    let (router, client, server_id) = serving(server).await;
    let connection = client.connect(server_id, TEAM_BLOB_ALPN).await.unwrap();
    let (mut send, _recv) = connection.open_bi().await.unwrap();
    // A complete request, signed by a key no team knows, for a digest nobody serves...
    send.write_all(&signed_request(&[9; 32], 64, &outsider(3), &client.id()))
        .await
        .unwrap();
    send.finish().unwrap();
    // ...is answered and closed by the serving device within its short wait, without
    // waiting for this peer to close it.
    let closed = tokio::time::timeout(Duration::from_secs(5), connection.closed())
        .await
        .expect("the refused request lingers");
    assert!(
        matches!(&closed, ConnectionError::ApplicationClosed(close) if close.error_code == NOT_HELD),
        "{closed:?}"
    );
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_persisted_blob_under_a_wrong_size_is_refused_without_charge_or_read() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let (blob, blob_hash) = stored_blob(&db, &team).await;
    let server = Arc::new(BlobServer::new(PublishedBlobs::default(), db).with_secret_key(&secret));
    assert_short_request_refused(&server, &signer_of(&secret), &blob_hash, blob.len()).await;
}
