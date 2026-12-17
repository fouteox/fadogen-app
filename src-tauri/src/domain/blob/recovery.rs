//! SQLite commits the profile and its recovery decision together. Until then
//! the active key remains unchanged. Startup replays that decision before sync.
use super::{model::UserBlob, repository, service::decrypt_blob};
use crate::domain::identity::{
    error::{IdentityError, Result},
    service,
};
use crate::infra::keychain;
use age::secrecy::{ExposeSecret, SecretString};
use sqlx::SqlitePool;

const CANDIDATE: &str = "recovery_candidate";
static RESTORE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Serialize account creation and recovery through the final keychain write.
pub(crate) async fn begin(pool: &SqlitePool) -> Result<tokio::sync::MutexGuard<'static, ()>> {
    let guard = RESTORE.lock().await;
    finish(pool).await?;
    Ok(guard)
}

pub async fn resume(pool: &SqlitePool) -> Result<()> {
    drop(begin(pool).await?);
    Ok(())
}

async fn finish(pool: &SqlitePool) -> Result<()> {
    let committed: Option<bool> =
        sqlx::query_scalar("SELECT committed FROM recovery_journal WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    let Some(committed) = committed else {
        return Ok(());
    };
    if committed {
        let encrypted = repository::get_encrypted(pool).await?;
        // A restart after removing the temporary key can already use the active one.
        let key: SecretString = match keychain::get_credential_async(CANDIDATE).await? {
            Some(value) => value.into(),
            None => service::require_private_key()?.into(),
        };
        let blob = decrypt_blob(&encrypted, key.expose_secret())?;
        service::save_private_key_async(key.expose_secret()).await?;
        crate::domain::teams::sync::personal::reconcile_github_token(&blob.github_token).await?;
    }
    keychain::delete_credential_async(CANDIDATE).await?;
    sqlx::query("DELETE FROM recovery_journal WHERE id = 1")
        .execute(pool)
        .await?;
    Ok(())
}

pub(super) async fn restore(
    pool: &SqlitePool,
    encrypted: &[u8],
    key: &str,
    blob: &UserBlob,
    version: u64,
) -> Result<()> {
    let _guard = begin(pool).await?;
    sqlx::query("INSERT INTO recovery_journal (id, committed) VALUES (1, 0)")
        .execute(pool)
        .await?;
    let result = write_snapshot(pool, encrypted, key, blob, version).await;
    // Even a failed COMMIT must be resolved from the durable decision.
    finish(pool).await?;
    result
}

async fn write_snapshot(
    pool: &SqlitePool,
    encrypted: &[u8],
    key: &str,
    blob: &UserBlob,
    version: u64,
) -> Result<()> {
    use crate::domain::teams::{service::TeamService, sync::peers::PersonalPeerRepository};
    let now = crate::infra::now_rfc3339();
    let mut tx = pool.begin().await?;
    repository::upsert(&mut *tx, encrypted, &now).await?;
    TeamService::restore_teams(&mut tx, &blob.local_teams)
        .await
        .map_err(|error| IdentityError::Blob(error.to_string()))?;
    // A restart after COMMIT must not offer to create a new identity over
    // the recovered profile, even if the webview never got the response.
    sqlx::query("UPDATE settings SET current_team_id = ?, onboarding_completed = 1 WHERE id = 1")
        .bind(&blob.current_team_id)
        .execute(&mut *tx)
        .await?;
    PersonalPeerRepository::replace_snapshot_on(&mut tx, &blob.device_node_ids, version)
        .await
        .map_err(|error| IdentityError::Blob(error.to_string()))?;
    sqlx::query("UPDATE recovery_journal SET committed = 1 WHERE id = 1")
        .execute(&mut *tx)
        .await?;
    keychain::set_credential_async(CANDIDATE, key.to_owned()).await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::blob::service::{encrypt_blob, get_user_blob};

    #[test]
    fn startup_replays_only_committed_snapshots_and_can_repeat() {
        let _guard = keychain::test_support::setup_mock_keychain();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(check_replay());
    }

    async fn check_replay() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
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
}
