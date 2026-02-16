//! Blob service - business logic for user blob management.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use chrono::Utc;
use sqlx::SqlitePool;

use crate::domain::identity;
use crate::domain::teams::{crypto, service::TeamService};
use crate::error::{AppError, Result};

use super::model::{UserBlob, UserBlobFile};

/// Encrypts a UserBlob with the given age public key.
pub fn encrypt_blob(blob: &UserBlob, public_key: &str) -> Result<Vec<u8>> {
    let json = serde_json::to_vec(blob)
        .map_err(|e| AppError::Blob(format!("Failed to serialize blob: {}", e)))?;
    crypto::encrypt_for_recipients(&json, &[public_key])
        .map_err(|e| AppError::Blob(format!("Encryption failed: {}", e)))
}

/// Decrypts an encrypted blob with the given age private key.
pub fn decrypt_blob(encrypted: &[u8], private_key: &str) -> Result<UserBlob> {
    let decrypted = crypto::decrypt(encrypted, private_key)
        .map_err(|e| AppError::Blob(format!("Decryption failed: {}", e)))?;
    serde_json::from_slice(&decrypted)
        .map_err(|e| AppError::Blob(format!("Failed to parse blob: {}", e)))
}

/// Checks if a user blob exists in the database.
pub async fn has_user_blob(pool: &SqlitePool) -> Result<bool> {
    super::repository::exists(pool).await
}

/// Creates a new user blob and default team atomically in a single transaction.
/// Cross-domain by design: bootstraps both blob and team in one atomic operation
/// to avoid partial state on first-time setup.
pub async fn create_user_with_default_team(
    public_key: &str,
    user_name: &str,
    default_team_name: &str,
    pool: &SqlitePool,
) -> Result<()> {
    let blob = UserBlob::new();
    let encrypted = encrypt_blob(&blob, public_key)?;
    let now = Utc::now().to_rfc3339();
    let team_id = uuid::Uuid::new_v4().to_string();

    let mut tx = pool.begin().await?;

    super::repository::upsert(&mut *tx, &encrypted, &now).await?;
    TeamService::create_team_in_tx(
        &mut tx,
        &team_id,
        default_team_name,
        None,
        public_key,
        user_name,
    )
    .await?;

    tx.commit().await?;

    log::info!(
        "[Blob] Created user blob and default team {} in transaction",
        team_id
    );
    Ok(())
}

/// Reads and decrypts the user blob from the database.
pub async fn get_user_blob(pool: &SqlitePool) -> Result<UserBlob> {
    let encrypted = super::repository::get_encrypted(pool).await?;
    let private_key = identity::service::require_private_key()?;
    decrypt_blob(&encrypted, &private_key)
}

/// Updates the user blob in the database.
pub async fn update_user_blob(blob: &UserBlob, pool: &SqlitePool) -> Result<()> {
    if !has_user_blob(pool).await? {
        return Err(AppError::Blob("User blob does not exist".into()));
    }

    let mut updated_blob = blob.clone();
    updated_blob.touch();
    save_blob(&updated_blob, pool).await?;
    log::info!("[Blob] Updated user blob");
    Ok(())
}

/// Saves a blob encrypted to the database (internal helper).
async fn save_blob(blob: &UserBlob, pool: &SqlitePool) -> Result<()> {
    let private_key = identity::service::require_private_key()?;
    let public_key = identity::service::derive_public_key(&private_key)?;
    let encrypted = encrypt_blob(blob, &public_key)?;
    let now = Utc::now().to_rfc3339();
    super::repository::update(pool, &encrypted, &now).await
}

/// Imports a blob from a local file path.
/// Reads the JSON file with Base64-encoded encrypted data, decrypts it,
/// saves it to the database, and restores local teams.
pub async fn import_user_blob_from_file(
    file_path: &str,
    user_name: Option<&str>,
    pool: &SqlitePool,
) -> Result<UserBlob> {
    let private_key = identity::service::require_private_key()?;

    let path = std::path::Path::new(file_path);
    if !path.exists() {
        return Err(AppError::Blob("Blob file does not exist".into()));
    }

    let content = tokio::fs::read_to_string(path)
        .await
        .map_err(|e| AppError::Blob(format!("Failed to read blob file: {}", e)))?;

    if content.is_empty() {
        return Err(AppError::Blob("Blob file is empty".into()));
    }

    let blob_file: UserBlobFile = serde_json::from_str(&content)
        .map_err(|e| AppError::Blob(format!("Invalid user.spin format: {}", e)))?;

    let encrypted = BASE64
        .decode(&blob_file.data)
        .map_err(|e| AppError::Blob(format!("Invalid Base64 data: {}", e)))?;

    import_and_restore(&encrypted, &private_key, user_name, pool).await
}


/// Decrypts an encrypted blob, saves it, and restores local teams.
async fn import_and_restore(
    encrypted: &[u8],
    private_key: &str,
    user_name: Option<&str>,
    pool: &SqlitePool,
) -> Result<UserBlob> {
    let blob = import_encrypted_blob(encrypted, private_key, pool).await?;

    if !blob.local_teams.is_empty() {
        let team_service = TeamService::with_key(pool.clone(), private_key.to_string());
        team_service
            .import_local_teams_from_blob(blob.local_teams.clone(), user_name)
            .await?;
    }

    Ok(blob)
}

/// Prepares the user blob JSON for export (includes local teams backup).
pub async fn prepare_export_blob(pool: &SqlitePool) -> Result<String> {
    if !has_user_blob(pool).await? {
        return Err(AppError::Blob("User blob does not exist".into()));
    }

    let private_key = identity::service::require_private_key()?;
    let public_key = identity::service::derive_public_key(&private_key)?;

    let mut current_blob = get_user_blob(pool).await?;

    let team_service = TeamService::with_key(pool.clone(), private_key);
    let local_teams = team_service.export_local_teams_for_blob().await?;
    current_blob.local_teams = local_teams;
    current_blob.touch();
    let encrypted = encrypt_blob(&current_blob, &public_key)?;

    let export_file = UserBlobFile {
        data: BASE64.encode(&encrypted),
    };

    serde_json::to_string_pretty(&export_file)
        .map_err(|e| AppError::Blob(format!("Failed to serialize: {}", e)))
}

/// Internal helper: decrypts an encrypted blob and saves it to the database.
async fn import_encrypted_blob(
    encrypted: &[u8],
    private_key: &str,
    pool: &SqlitePool,
) -> Result<UserBlob> {
    let blob = decrypt_blob(encrypted, private_key)?;
    let now = Utc::now().to_rfc3339();
    super::repository::upsert(pool, encrypted, &now).await?;
    Ok(blob)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::identity::service as identity_service;

    #[test]
    fn test_user_blob_default() {
        let blob = UserBlob::new();
        assert!(blob.local_teams.is_empty());
        assert!(blob.created_at > 0);
        assert_eq!(blob.created_at, blob.updated_at);
    }

    #[test]
    fn test_user_blob_touch() {
        let mut blob = UserBlob::new();
        let original_created = blob.created_at;
        let original_updated = blob.updated_at;

        std::thread::sleep(std::time::Duration::from_millis(10));
        blob.touch();

        assert!(blob.updated_at >= original_updated);
        assert_eq!(blob.created_at, original_created);
    }

    #[test]
    fn test_blob_serialization() {
        let blob = UserBlob {
            local_teams: Vec::new(),
            created_at: 1234567890,
            updated_at: 1234567890,
        };

        let json = serde_json::to_string(&blob).unwrap();
        let parsed: UserBlob = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.local_teams.len(), 0);
        assert_eq!(parsed.created_at, blob.created_at);
        assert_eq!(parsed.updated_at, blob.updated_at);
    }

    #[test]
    fn test_encrypt_decrypt_blob() {
        let keypair = identity_service::test_keypair();
        let blob = UserBlob::new();

        let encrypted = encrypt_blob(&blob, &keypair.public_key).unwrap();
        assert!(!encrypted.starts_with(b"{"));

        let decrypted = decrypt_blob(&encrypted, &keypair.private_key).unwrap();
        assert_eq!(decrypted.local_teams.len(), blob.local_teams.len());
    }

    #[test]
    fn test_encrypt_decrypt_with_data() {
        let keypair = identity_service::test_keypair();

        let blob = UserBlob::new();

        let encrypted = encrypt_blob(&blob, &keypair.public_key).unwrap();
        let decrypted = decrypt_blob(&encrypted, &keypair.private_key).unwrap();

        assert!(decrypted.local_teams.is_empty());
    }

    #[test]
    fn test_decrypt_with_wrong_key_fails() {
        let keypair1 = identity_service::test_keypair();
        let keypair2 = identity_service::test_keypair();

        let blob = UserBlob::new();
        let encrypted = encrypt_blob(&blob, &keypair1.public_key).unwrap();

        let result = decrypt_blob(&encrypted, &keypair2.private_key);
        assert!(result.is_err());
    }
}
