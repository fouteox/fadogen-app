use super::*;

#[tokio::test]
async fn one_member_cannot_spend_the_response_budget_of_the_others() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let other_secret = crypto::test_helpers::generate_secret_key();
    TeamService::with_key(db.clone(), secret.clone())
        .add_member(
            &team,
            &crate::domain::identity::service::derive_public_key(&other_secret).unwrap(),
            &crypto::verifying_key_to_base64(&signer_of(&other_secret).verifying_key()),
            "Other",
            TeamRole::Member,
        )
        .await
        .unwrap();
    let (blob, blob_hash) = stored_blob(&db, &team).await;
    let server = BlobServer::new(PublishedBlobs::default(), db)
        .with_secret_key(&secret)
        .with_response_budget(3 * blob.len(), blob.len());
    let (router, member, server_id) = serving(server).await;
    let second_endpoint = another_device(&router).await;
    let other = another_device(&router).await;
    // A member gets its share of the window, then nothing more, from any endpoint...
    assert_eq!(
        fetch(
            &member,
            &signer_of(&secret),
            server_id,
            &blob_hash,
            blob.len()
        )
        .await
        .unwrap(),
        blob
    );
    for device in [&member, &second_endpoint] {
        let refused = fetch(
            device,
            &signer_of(&secret),
            server_id,
            &blob_hash,
            blob.len(),
        )
        .await
        .unwrap_err();
        assert!(refused.to_string().contains("does not hold"), "{refused}");
    }
    // ...while another member is still served.
    assert_eq!(
        fetch(
            &other,
            &signer_of(&other_secret),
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
async fn throwaway_endpoints_cannot_spend_the_budget_a_member_needs() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let (blob, blob_hash) = stored_blob(&db, &team).await;
    // The window answers four copies of the blob, one per signing identity.
    let server = BlobServer::new(PublishedBlobs::default(), db)
        .with_secret_key(&secret)
        .with_response_budget(4 * blob.len(), blob.len());
    let (router, member, server_id) = serving(server).await;
    // Endpoint and signing keys cost nothing, yet four fresh ones spend nothing...
    for seed in 1..=4 {
        let throwaway = another_device(&router).await;
        let _ = fetch(
            &throwaway,
            &outsider(seed),
            server_id,
            &blob_hash,
            blob.len(),
        )
        .await;
    }
    // ...and the team member still gets the blob.
    assert_eq!(
        fetch(
            &member,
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
async fn a_blob_larger_than_a_share_is_served_once_per_window() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let published = PublishedBlobs::default();
    let blob = "x".repeat(1_024);
    let blob_hash = published.insert(&team, &blob);
    // Each signing identity's share of the window is smaller than the blob...
    let server = BlobServer::new(published, db)
        .with_secret_key(&secret)
        .with_response_budget(64 * blob.len(), blob.len() / 2);
    let (router, member, server_id) = serving(server).await;
    // ...yet the member still gets it once, then nothing more within the window.
    assert_eq!(
        fetch(
            &member,
            &signer_of(&secret),
            server_id,
            &blob_hash,
            blob.len()
        )
        .await
        .unwrap(),
        blob
    );
    let refused = fetch(
        &member,
        &signer_of(&secret),
        server_id,
        &blob_hash,
        blob.len(),
    )
    .await
    .unwrap_err();
    assert!(refused.to_string().contains("does not hold"), "{refused}");
    router.shutdown().await.unwrap();
}
