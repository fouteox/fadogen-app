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

async fn decision(pool: &SqlitePool) -> Result<Option<bool>> {
    Ok(
        sqlx::query_scalar("SELECT committed FROM recovery_journal WHERE id = 1")
            .fetch_optional(pool)
            .await?,
    )
}

/// An unrelated command must never overwrite a profile awaiting its key.
pub(crate) async fn begin(pool: &SqlitePool) -> Result<tokio::sync::MutexGuard<'static, ()>> {
    let guard = RESTORE.lock().await;
    match decision(pool).await? {
        Some(true) => {
            return Err(IdentityError::Identity(
                "Finish recovering the existing profile with its recovery phrase and backup first."
                    .into(),
            ));
        }
        Some(false) => discard_candidate(pool).await?,
        None => {}
    }
    Ok(guard)
}

async fn discard_candidate(pool: &SqlitePool) -> Result<()> {
    keychain::delete_credential_async(CANDIDATE).await?;
    sqlx::query("DELETE FROM recovery_journal WHERE id = 1 AND committed = 0")
        .execute(pool)
        .await?;
    Ok(())
}

/// Keep startup and the webview in onboarding until the committed profile is usable.
pub async fn resume(pool: &SqlitePool) -> Result<()> {
    let _guard = RESTORE.lock().await;
    match decision(pool).await? {
        None => return Ok(()),
        Some(false) => return discard_candidate(pool).await,
        Some(true) => {}
    }
    let encrypted = repository::get_encrypted(pool).await?;
    if resume_with_stored_key(pool, &encrypted).await.is_err() {
        log::warn!("[Blob] Recovery is pending. Keeping synchronization disabled.");
        sqlx::query("UPDATE settings SET onboarding_completed = 0 WHERE id = 1")
            .execute(pool)
            .await?;
    }
    Ok(())
}

async fn resume_with_stored_key(pool: &SqlitePool, encrypted: &[u8]) -> Result<()> {
    for name in [CANDIDATE, service::AGE_PRIVATE_KEY] {
        let Some(value) = keychain::get_credential_async(name).await? else {
            continue;
        };
        let key = SecretString::from(value);
        if let Ok(blob) = decrypt_blob(encrypted, key.expose_secret()) {
            return activate(pool, key.expose_secret(), &blob).await;
        }
    }
    Err(IdentityError::Identity(
        "No stored key opens the recovered profile".into(),
    ))
}

async fn activate(pool: &SqlitePool, key: &str, blob: &UserBlob) -> Result<()> {
    service::save_private_key_async(key).await?;
    crate::domain::teams::sync::personal::reconcile_github_token(&blob.github_token).await?;
    keychain::delete_credential_async(CANDIDATE).await?;
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE settings SET onboarding_completed = 1 WHERE id = 1")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM recovery_journal WHERE id = 1")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn restore(
    pool: &SqlitePool,
    encrypted: &[u8],
    key: &str,
    blob: UserBlob,
    version: u64,
) -> Result<UserBlob> {
    let _guard = RESTORE.lock().await;
    match decision(pool).await? {
        Some(true) => {
            // A valid but unrelated backup must not replace the committed snapshot.
            let saved = repository::get_encrypted(pool).await?;
            let committed = decrypt_blob(&saved, key)?;
            activate(pool, key, &committed).await?;
            return Ok(committed);
        }
        Some(false) => discard_candidate(pool).await?,
        None => {}
    }
    sqlx::query("INSERT INTO recovery_journal (id, committed) VALUES (1, 0)")
        .execute(pool)
        .await?;
    if let Err(error) = write_snapshot(pool, encrypted, key, &blob, version).await
        && decision(pool).await? != Some(true)
    {
        discard_candidate(pool).await?;
        return Err(error);
    }
    activate(pool, key, &blob).await?;
    Ok(blob)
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
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    // The active key may be gone. Authenticate the previous local snapshot
    // with the supplied key before carrying over addresses or a version.
    let previous: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT encrypted_data FROM user_blob WHERE id = 1")
            .fetch_optional(&mut *tx)
            .await?;
    let same_identity = previous.is_some_and(|bytes| decrypt_blob(&bytes, key).is_ok());
    let version = if same_identity {
        let local: i64 =
            sqlx::query_scalar("SELECT personal_blob_version FROM settings WHERE id = 1")
                .fetch_one(&mut *tx)
                .await?;
        version.max(u64::try_from(local).map_err(|error| sqlx::Error::Decode(error.into()))?)
    } else {
        version
    };
    repository::upsert(&mut *tx, encrypted, &now).await?;
    TeamService::restore_teams(&mut tx, &blob.local_teams)
        .await
        .map_err(|error| IdentityError::Blob(error.to_string()))?;
    sqlx::query("UPDATE settings SET current_team_id = ?, onboarding_completed = 0 WHERE id = 1")
        .bind(&blob.current_team_id)
        .execute(&mut *tx)
        .await?;
    if same_identity && blob.device_node_ids.is_empty() {
        crate::domain::settings::repository::set_personal_blob_version(&mut *tx, version).await?;
    } else {
        PersonalPeerRepository::replace_snapshot_on(&mut tx, &blob.device_node_ids, version)
            .await
            .map_err(|error| IdentityError::Blob(error.to_string()))?;
    }
    sqlx::query("UPDATE recovery_journal SET committed = 1 WHERE id = 1")
        .execute(&mut *tx)
        .await?;
    keychain::set_credential_async(CANDIDATE, key.to_owned()).await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests;
