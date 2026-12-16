use super::*;

#[sqlx::test]
async fn a_request_that_never_completes_is_dropped_at_the_deadline(pool: SqlitePool) {
    let server =
        BlobServer::new(PublishedBlobs::default(), pool).with_deadline(Duration::from_millis(200));
    let (router, client, server_id) = serving(server).await;
    let connection = client.connect(server_id, TEAM_BLOB_ALPN).await.unwrap();
    let (mut send, _recv) = connection.open_bi().await.unwrap();
    // Fewer bytes than a request, on a stream the client never finishes.
    send.write_all(&[0u8; 8]).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), connection.closed())
        .await
        .expect("the server must give up on a request that never completes");
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn only_a_current_member_reads_a_team_blob() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let (blob, blob_hash) = stored_blob(&db, &team).await;
    let server = BlobServer::new(PublishedBlobs::default(), db).with_secret_key(&secret);
    let (router, client, server_id) = serving(server).await;
    // A valid signature from a key the team does not know reads nothing.
    let refused = fetch(&client, &outsider(7), server_id, &blob_hash, blob.len())
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("does not hold"), "{refused}");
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
async fn a_member_request_relayed_from_another_endpoint_reads_nothing() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let (blob, blob_hash) = stored_blob(&db, &team).await;
    let server = BlobServer::new(PublishedBlobs::default(), db).with_secret_key(&secret);
    let (router, member, server_id) = serving(server).await;
    let relay = another_device(&router).await;
    let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
    // The member signed for its own endpoint, and the relay replays those bytes.
    let request = signed_request(&digest, blob.len(), &signer_of(&secret), &member.id());
    let connection = relay.connect(server_id, TEAM_BLOB_ALPN).await.unwrap();
    let (mut send, mut recv) = connection.open_bi().await.unwrap();
    send.write_all(&request).await.unwrap();
    send.finish().unwrap();
    // The serving device refuses it with an empty answer, or with its close code when
    // that arrives first, sending no byte either way.
    match recv.read_to_end(MAX_TEAM_BLOB_BYTES).await {
        Ok(answer) => assert!(answer.is_empty()),
        Err(refused) => assert!(
            matches!(
                &refused,
                iroh::endpoint::ReadToEndError::Read(ReadError::ConnectionLost(
                    ConnectionError::ApplicationClosed(close)
                )) if close.error_code == NOT_HELD
            ),
            "{refused:?}"
        ),
    }
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_request_naming_another_size_than_it_signs_reads_nothing() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let published = PublishedBlobs::default();
    let blob_hash = published.insert(&team, "published");
    let server = BlobServer::new(published, db).with_secret_key(&secret);
    let (router, member, server_id) = serving(server).await;
    let digest: Digest = hex::decode(&blob_hash).unwrap().try_into().unwrap();
    // The member signed one byte more than the blob holds, and the request then names
    // the exact length of the blob.
    let mut request = signed_request(
        &digest,
        "published".len() + 1,
        &signer_of(&secret),
        &member.id(),
    );
    request[32..40].copy_from_slice(&("published".len() as u64).to_be_bytes());
    let connection = member.connect(server_id, TEAM_BLOB_ALPN).await.unwrap();
    let (mut send, mut recv) = connection.open_bi().await.unwrap();
    send.write_all(&request).await.unwrap();
    send.finish().unwrap();
    // The serving device refuses it with an empty answer, or with its close code when
    // that arrives first, sending no byte either way.
    match recv.read_to_end(MAX_TEAM_BLOB_BYTES).await {
        Ok(answer) => assert!(answer.is_empty()),
        Err(refused) => assert!(
            matches!(
                &refused,
                iroh::endpoint::ReadToEndError::Read(ReadError::ConnectionLost(
                    ConnectionError::ApplicationClosed(close)
                )) if close.error_code == NOT_HELD
            ),
            "{refused:?}"
        ),
    }
    router.shutdown().await.unwrap();
}
