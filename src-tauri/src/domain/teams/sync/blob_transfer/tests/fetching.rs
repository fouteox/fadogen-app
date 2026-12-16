use super::*;

#[tokio::test]
async fn a_member_fetches_a_published_team_blob() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let published = PublishedBlobs::default();
    let blob_hash = published.insert(&team, "published");
    let server = BlobServer::new(published, db).with_secret_key(&secret);
    let (router, client, server_id) = serving(server).await;
    assert_eq!(
        fetch(
            &client,
            &signer_of(&secret),
            server_id,
            &blob_hash,
            "published".len()
        )
        .await
        .unwrap(),
        "published"
    );
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_persisted_team_blob_is_served_without_being_published() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let (blob, blob_hash) = stored_blob(&db, &team).await;
    let server = BlobServer::new(PublishedBlobs::default(), db).with_secret_key(&secret);
    let (router, client, server_id) = serving(server).await;
    assert_eq!(
        fetch(
            &client,
            &signer_of(&secret),
            server_id,
            &blob_hash,
            blob.len()
        )
        .await
        .unwrap(),
        blob
    );
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_blob_the_provider_does_not_hold_is_not_found() {
    let (db, secret, _, _) = shared_tests::setup().await;
    let server = BlobServer::new(PublishedBlobs::default(), db).with_secret_key(&secret);
    let (router, client, server_id) = serving(server).await;
    let error = fetch(
        &client,
        &signer_of(&secret),
        server_id,
        &crypto::sha256_hex(b"never published"),
        MAX_TEAM_BLOB_BYTES,
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("does not hold"), "{error}");
    router.shutdown().await.unwrap();
}

/// Answers every request with bytes matching no requested digest.
#[derive(Debug)]
struct ForgingServer;

impl ProtocolHandler for ForgingServer {
    async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
        forge(&connection).await.map_err(AcceptError::from_boxed)
    }
}

async fn forge(
    connection: &Connection,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (mut send, mut recv) = connection.accept_bi().await?;
    let mut request = [0u8; REQUEST_BYTES];
    recv.read_exact(&mut request).await?;
    send.write_all(b"forged").await?;
    send.finish()?;
    let _ = tokio::time::timeout(SERVE_LINGER, connection.closed()).await;
    Ok(())
}

#[tokio::test]
async fn bytes_that_do_not_match_the_digest_are_refused() {
    let (router, client, server) = serving(ForgingServer).await;
    let error = fetch(
        &client,
        &outsider(1),
        server,
        &crypto::sha256_hex(b"expected"),
        MAX_TEAM_BLOB_BYTES,
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("does not match"), "{error}");
    router.shutdown().await.unwrap();
}

#[test]
fn published_blobs_keep_the_most_recent() {
    let published = PublishedBlobs::default();
    let held = |blob: &[u8]| published.find(&crypto::sha256(blob)).is_some();
    published.insert("team", "oldest");
    for index in 0..PUBLISHED_CAPACITY {
        published.insert("team", &format!("blob {index}"));
    }
    assert!(!held(b"oldest"));
    let newest = format!("blob {}", PUBLISHED_CAPACITY - 1);
    assert!(held(newest.as_bytes()));
    // Publishing again moves a blob back to the most recent end.
    published.insert("team", "blob 0");
    published.insert("team", "one more");
    assert!(held(b"blob 0"));
    assert!(!held(b"blob 1"));
}
