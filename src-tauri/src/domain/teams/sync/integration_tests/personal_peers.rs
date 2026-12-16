use super::*;

#[test]
fn publishing_keeps_peers_discovered_since_subscription() {
    let _guard = crate::infra::keychain::test_support::setup_mock_keychain();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let db = shared_tests::pool().await;
            let secret = crypto::test_helpers::generate_secret_key();
            let (device, _lookup) = replica(quiet(), &db, &secret).await;
            device
                .subscribe_personal_topic(&quiet(), &db, &secret)
                .await
                .unwrap();

            // NeighborUp records a new address after the initial bootstrap.
            let peers = peers::PersonalPeerRepository::new(db.clone());
            let (other, _lookup) = loopback_endpoint().await;
            let neighbor = other.id().to_string();
            peers.upsert(&neighbor).await.unwrap();
            device.broadcast_personal_blob(&db, &secret).await.unwrap();

            let persisted = peers.node_ids().await.unwrap();
            assert!(persisted.contains(&neighbor));
            assert_eq!(
                crate::domain::settings::repository::get_personal_blob_version(&db)
                    .await
                    .unwrap(),
                1
            );
            // A newer snapshot from another device need not list the exporter.
            let local = device.endpoint.id().to_string();
            peers
                .replace_snapshot(std::slice::from_ref(&neighbor), 2)
                .await
                .unwrap();
            *device.personal_version.write().await = 2;
            assert!(!peers.node_ids().await.unwrap().contains(&local));

            device.broadcast_personal_blob(&db, &secret).await.unwrap();
            let persisted = peers.node_ids().await.unwrap();
            assert!(persisted.contains(&local));
            assert!(persisted.contains(&neighbor));
            assert_eq!(
                crate::domain::settings::repository::get_personal_blob_version(&db)
                    .await
                    .unwrap(),
                3
            );
            device.stop().await.unwrap();
            other.close().await;
        });
}

#[tokio::test]
async fn same_version_adds_only_missing_devices() {
    let db = shared_tests::pool().await;
    let peers = peers::PersonalPeerRepository::new(db);
    peers.upsert("local").await.unwrap();
    let incoming = ["remote".to_string(), "remote".to_string()];
    assert_eq!(peers.merge(&incoming).await.unwrap(), 1);
    assert_eq!(peers.merge(&incoming).await.unwrap(), 0);
    assert_eq!(peers.node_ids().await.unwrap(), ["local", "remote"]);
}

#[tokio::test]
async fn a_failed_version_write_preserves_the_previous_devices() {
    let db = shared_tests::pool().await;
    let peers = peers::PersonalPeerRepository::new(db.clone());
    peers.upsert("local").await.unwrap();
    sqlx::query("CREATE TRIGGER reject_update BEFORE UPDATE OF personal_blob_version ON settings BEGIN SELECT RAISE(ABORT, 'no write'); END")
        .execute(&db).await.unwrap();
    let error = peers
        .replace_snapshot(&["remote".into()], 2)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("no write"));
    assert_eq!(peers.node_ids().await.unwrap(), ["local"]);
}
