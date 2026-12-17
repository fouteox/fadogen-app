use super::*;
use crate::domain::blob::service::{encrypt_blob, get_user_blob};

fn with_keychain(test: impl Future<Output = ()>) {
    let _guard = keychain::test_support::setup_mock_keychain();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(test);
}

async fn database() -> SqlitePool {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::migrate!().run(&pool).await.unwrap();
    pool
}

#[test]
fn startup_replays_only_committed_snapshots_and_can_repeat() {
    with_keychain(check_replay());
}

async fn check_replay() {
    let pool = database().await;
    let original = service::test_keypair();
    let candidate = service::test_keypair();
    service::save_private_key_async(&original.private_key)
        .await
        .unwrap();
    sqlx::query("INSERT INTO recovery_journal VALUES (1, 0)")
        .execute(&pool)
        .await
        .unwrap();
    keychain::set_credential_async(CANDIDATE, candidate.private_key.clone())
        .await
        .unwrap();
    resume(&pool).await.unwrap();
    assert!(!keychain::has_credential(CANDIDATE).unwrap());
    assert_eq!(
        service::derive_public_key(&service::require_private_key().unwrap()).unwrap(),
        original.public_key
    );

    let blob = UserBlob {
        personal_blob_version: 41,
        device_node_ids: vec!["peer".into()],
        ..Default::default()
    };
    let encrypted = encrypt_blob(&blob, &candidate.public_key).unwrap();
    sqlx::query("INSERT INTO recovery_journal VALUES (1, 0)")
        .execute(&pool)
        .await
        .unwrap();
    write_snapshot(&pool, &encrypted, &candidate.private_key, &blob, 42)
        .await
        .unwrap();
    // Simulate process exit immediately after SQLite commit.
    assert!(get_user_blob(&pool).await.is_err());
    resume(&pool).await.unwrap();
    resume(&pool).await.unwrap();
    assert_eq!(
        get_user_blob(&pool).await.unwrap().personal_blob_version,
        41
    );
    assert!(!keychain::has_credential(CANDIDATE).unwrap());
    let settings: (bool, i64) = sqlx::query_as(
        "SELECT onboarding_completed, personal_blob_version FROM settings WHERE id = 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(settings, (true, 42));
}

async fn committed_profile(pool: &SqlitePool, identity: &service::KeyPair) -> Vec<u8> {
    let blob = UserBlob {
        personal_blob_version: 41,
        ..Default::default()
    };
    let encrypted = encrypt_blob(&blob, &identity.public_key).unwrap();
    sqlx::query("INSERT INTO recovery_journal VALUES (1, 0)")
        .execute(pool)
        .await
        .unwrap();
    write_snapshot(pool, &encrypted, &identity.private_key, &blob, 42)
        .await
        .unwrap();
    encrypted
}

async fn completed(pool: &SqlitePool) -> bool {
    sqlx::query_scalar("SELECT onboarding_completed FROM settings WHERE id = 1")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[test]
fn corrupt_candidate_does_not_hide_the_working_active_key() {
    with_keychain(async {
        let pool = database().await;
        let identity = service::test_keypair();
        committed_profile(&pool, &identity).await;
        service::save_private_key_async(&identity.private_key)
            .await
            .unwrap();
        keychain::set_credential_async(CANDIDATE, "invalid".into())
            .await
            .unwrap();
        resume(&pool).await.unwrap();
        assert!(completed(&pool).await);
        assert!(decision(&pool).await.unwrap().is_none());
        assert!(!keychain::has_credential(CANDIDATE).unwrap());
        get_user_blob(&pool).await.unwrap();
    });
}

#[test]
fn lost_keys_require_a_matching_backup_before_sync_or_writes() {
    with_keychain(async {
        let pool = database().await;
        let identity = service::test_keypair();
        let other = service::test_keypair();
        let saved = committed_profile(&pool, &identity).await;
        keychain::delete_credential_async(service::AGE_PRIVATE_KEY)
            .await
            .unwrap();
        keychain::delete_credential_async(CANDIDATE).await.unwrap();
        sqlx::query("UPDATE settings SET onboarding_completed = 1")
            .execute(&pool)
            .await
            .unwrap();
        resume(&pool).await.unwrap();
        assert!(!completed(&pool).await);
        assert!(begin(&pool).await.is_err());
        let other_blob = UserBlob::new();
        let encrypted = encrypt_blob(&other_blob, &other.public_key).unwrap();
        assert!(
            restore(&pool, &encrypted, &other.private_key, other_blob, 1)
                .await
                .is_err()
        );
        assert_eq!(repository::get_encrypted(&pool).await.unwrap(), saved);
        assert_eq!(decision(&pool).await.unwrap(), Some(true));
        assert!(!keychain::has_credential(service::AGE_PRIVATE_KEY).unwrap());
        // A different export for the right identity can unlock the interrupted snapshot.
        let older = UserBlob::new();
        let export = encrypt_blob(&older, &identity.public_key).unwrap();
        let recovered = restore(&pool, &export, &identity.private_key, older, 1)
            .await
            .unwrap();
        assert_eq!(recovered.personal_blob_version, 41);
        assert_eq!(repository::get_encrypted(&pool).await.unwrap(), saved);
        for _ in 0..2 {
            resume(&pool).await.unwrap();
            assert!(completed(&pool).await);
            assert!(decision(&pool).await.unwrap().is_none());
            get_user_blob(&pool).await.unwrap();
        }
    });
}

#[test]
fn empty_address_list_retains_only_the_same_profiles_peers_and_version() {
    with_keychain(async {
        let pool = database().await;
        let identity = service::test_keypair();
        let other = service::test_keypair();
        let first = UserBlob {
            device_node_ids: vec!["remote".into()],
            personal_blob_version: 54,
            ..Default::default()
        };
        let encrypted = encrypt_blob(&first, &identity.public_key).unwrap();
        restore(&pool, &encrypted, &identity.private_key, first, 55)
            .await
            .unwrap();
        keychain::delete_credential_async(service::AGE_PRIVATE_KEY)
            .await
            .unwrap();
        for (pair, expected) in [(&identity, (55, 1)), (&other, (43, 0))] {
            let backup = UserBlob {
                personal_blob_version: 42,
                ..Default::default()
            };
            let encrypted = encrypt_blob(&backup, &pair.public_key).unwrap();
            restore(&pool, &encrypted, &pair.private_key, backup, 43)
                .await
                .unwrap();
            let state:(i64,i64) = sqlx::query_as("SELECT personal_blob_version, (SELECT count(*) FROM personal_peers WHERE node_id = 'remote') FROM settings WHERE id = 1")
                .fetch_one(&pool).await.unwrap();
            assert_eq!(state, expected);
        }
    });
}
