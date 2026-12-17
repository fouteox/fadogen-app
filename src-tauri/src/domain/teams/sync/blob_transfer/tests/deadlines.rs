use super::*;

use super::super::client::fetch_within;
#[tokio::test]
async fn a_union_past_two_growth_budgets_reaches_a_member() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let published = PublishedBlobs::default();
    // Two offline branches at the growth budget, plus the removals and incidents that
    // no write refuses, merge into a blob larger than both budgets together.
    let union = "x".repeat(2 * TEAM_BLOB_GROWTH_BUDGET_BYTES + 1);
    let blob_hash = published.insert(&team, &union);
    let server = BlobServer::new(published, db).with_secret_key(&secret);
    let (router, member, server_id) = serving(server).await;
    let fetched = fetch(
        &member,
        &signer_of(&secret),
        server_id,
        &blob_hash,
        union.len(),
    )
    .await
    .unwrap();
    assert_eq!(fetched.len(), union.len());
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_large_blob_read_slowly_is_served_past_the_request_deadline() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let published = PublishedBlobs::default();
    let blob = "x".repeat(2 * TEAM_BLOB_GROWTH_BUDGET_BYTES);
    let blob_hash = published.insert(&team, &blob);
    let server = BlobServer::new(published, db)
        .with_secret_key(&secret)
        .with_deadline(Duration::from_millis(300));
    let (router, member, server_id) = serving(server).await;
    let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
    let connection = member.connect(server_id, TEAM_BLOB_ALPN).await.unwrap();
    let (mut send, mut recv) = connection.open_bi().await.unwrap();
    send.write_all(&signed_request(
        &digest,
        blob.len(),
        &signer_of(&secret),
        &member.id(),
    ))
    .await
    .unwrap();
    send.finish().unwrap();
    // The member reads at eight MiB a second, as a slow relayed path would, so the
    // response lasts about two seconds, far past the request deadline.
    let pace = 8.0 * 1024.0 * 1024.0;
    let started = Instant::now();
    let mut received = 0;
    let mut buffer = vec![0u8; 256 * 1024];
    while let Some(read) = recv.read(&mut buffer).await.unwrap() {
        received += read;
        let due = Duration::from_secs_f64(received as f64 / pace);
        if let Some(ahead) = due.checked_sub(started.elapsed()) {
            tokio::time::sleep(ahead).await;
        }
    }
    assert_eq!(received, blob.len());
    connection.close(RESPONSE_READ, b"response read");
    router.shutdown().await.unwrap();
}

/// Reads every request, then never answers.
#[derive(Debug)]
struct StallingServer;

impl ProtocolHandler for StallingServer {
    async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
        if let Ok((_send, mut recv)) = connection.accept_bi().await {
            let mut request = [0u8; REQUEST_BYTES];
            let _ = recv.read_exact(&mut request).await;
            let _ = connection.closed().await;
        }
        Ok(())
    }
}

#[tokio::test]
async fn a_provider_that_stalls_is_dropped_after_the_grace_whatever_the_announced_size() {
    let (router, client, server) = serving(StallingServer).await;
    let fetched = tokio::time::timeout(
        Duration::from_secs(5),
        fetch_within(
            Duration::from_millis(300),
            &client,
            &outsider(1),
            server,
            &crypto::sha256_hex(b"stalled"),
            MAX_TEAM_BLOB_BYTES,
        ),
    )
    .await
    .expect("a provider sending nothing must be dropped once the grace ends");
    let error = fetched.unwrap_err();
    assert!(error.to_string().contains("Timed out"), "{error}");
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_blob_announced_larger_than_peers_fetch_is_refused_before_connecting() {
    let (client, _) = crate::domain::teams::sync::loopback_endpoint().await;
    let nowhere = iroh::SecretKey::from_bytes(&[3u8; 32]).public();
    let error = tokio::time::timeout(
        Duration::from_secs(1),
        fetch(
            &client,
            &outsider(1),
            nowhere,
            &crypto::sha256_hex(b"any"),
            MAX_TEAM_BLOB_BYTES + 1,
        ),
    )
    .await
    .expect("the refusal needs no connection")
    .unwrap_err();
    assert!(error.to_string().contains("peers fetch"), "{error}");
}
