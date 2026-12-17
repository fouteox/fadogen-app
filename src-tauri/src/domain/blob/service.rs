//! Blob service - business logic for user blob management.

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use sqlx::SqlitePool;

use crate::domain::identity;
use crate::domain::identity::error::{IdentityError, Result};
use crate::domain::teams::crypto;
use crate::domain::teams::service::TeamService;

use super::model::{UserBlob, UserBlobFile};

/// Encrypts a UserBlob with the given age public key.
pub fn encrypt_blob(blob: &UserBlob, public_key: &str) -> Result<Vec<u8>> {
    let json = serde_json::to_vec(blob)
        .map_err(|e| IdentityError::Blob(format!("Failed to serialize blob: {}", e)))?;
    crypto::encrypt_for_recipients(&json, &[public_key])
        .map_err(|e| IdentityError::Blob(format!("Encryption failed: {}", e)))
}

/// Decrypts an encrypted blob with the given age private key.
pub fn decrypt_blob(encrypted: &[u8], private_key: &str) -> Result<UserBlob> {
    let decrypted = crypto::decrypt(encrypted, private_key)
        .map_err(|e| IdentityError::Blob(format!("Decryption failed: {}", e)))?;
    serde_json::from_slice(&decrypted)
        .map_err(|e| IdentityError::Blob(format!("Failed to parse blob: {}", e)))
}

/// Checks if a user blob exists in the database.
pub async fn has_user_blob(pool: &SqlitePool) -> Result<bool> {
    super::repository::exists(pool).await
}

/// Creates a new empty user blob.
pub async fn create_user_blob(public_key: &str, pool: &SqlitePool) -> Result<()> {
    let blob = UserBlob::new();
    let encrypted = encrypt_blob(&blob, public_key)?;
    let now = crate::infra::now_rfc3339();
    super::repository::upsert(pool, &encrypted, &now).await?;
    log::info!("[Blob] Created user blob");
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
        return Err(IdentityError::Blob("User blob does not exist".into()));
    }

    let mut updated_blob = blob.clone();
    updated_blob.touch();
    save_blob(&updated_blob, pool).await?;
    log::info!("[Blob] Updated user blob");
    Ok(())
}

fn require_keypair() -> Result<(String, String)> {
    let private_key = identity::service::require_private_key()?;
    let public_key = identity::service::derive_public_key(&private_key)?;
    Ok((private_key, public_key))
}

/// Saves a blob encrypted to the database (internal helper).
async fn save_blob(blob: &UserBlob, pool: &SqlitePool) -> Result<()> {
    let (_private_key, public_key) = require_keypair()?;
    let encrypted = encrypt_blob(blob, &public_key)?;
    let now = crate::infra::now_rfc3339();
    super::repository::update(pool, &encrypted, &now).await
}

/// Imports a blob from a local file path.
/// Reads the JSON file with Base64-encoded encrypted data, decrypts it,
/// saves it to the database, and restores local teams.
pub async fn import_user_blob_from_file(
    file_path: &str,
    private_key: &str,
    pool: &SqlitePool,
) -> Result<UserBlob> {
    let path = std::path::Path::new(file_path);
    if !path.exists() {
        return Err(IdentityError::Blob("Blob file does not exist".into()));
    }

    let content = tokio::fs::read_to_string(path)
        .await
        .map_err(|e| IdentityError::Blob(format!("Failed to read blob file: {}", e)))?;

    if content.is_empty() {
        return Err(IdentityError::Blob("Blob file is empty".into()));
    }

    let blob_file: UserBlobFile = serde_json::from_str(&content)
        .map_err(|e| IdentityError::Blob(format!("Invalid user.fadogen format: {}", e)))?;

    let encrypted = BASE64
        .decode(&blob_file.data)
        .map_err(|e| IdentityError::Blob(format!("Invalid Base64 data: {}", e)))?;

    import_and_restore(&encrypted, private_key, pool).await
}

/// Decrypts an encrypted blob, saves it, and restores local teams.
async fn import_and_restore(
    encrypted: &[u8],
    private_key: &str,
    pool: &SqlitePool,
) -> Result<UserBlob> {
    let blob = decrypt_blob(encrypted, private_key)?;
    // Import adds a device. Validate the next SQLite version before writing anything.
    let restored_version =
        crate::domain::settings::repository::next_personal_version(blob.personal_blob_version)?;
    let now = crate::infra::now_rfc3339();
    // Reject invalid files and database write failures before changing the keychain.
    // A refused keychain write drops the transaction without replacing the old blob.
    let mut tx = pool.begin().await?;
    super::repository::upsert(&mut *tx, encrypted, &now).await?;
    identity::service::commit_recovery(private_key, async move { Ok(tx.commit().await?) }).await?;

    if !blob.local_teams.is_empty() {
        let team_service = TeamService::with_key(pool.clone(), private_key.to_string());
        team_service
            .import_local_teams_from_blob(blob.local_teams.clone())
            .await
            .map_err(|e| IdentityError::Blob(e.to_string()))?;
    }

    if let Some(ref team_id) = blob.current_team_id {
        let team_repo = crate::domain::teams::repository::TeamRepository::new(pool.clone());
        team_repo
            .set_current_team_id(Some(team_id))
            .await
            .map_err(|e| IdentityError::Blob(e.to_string()))?;
    }

    crate::domain::teams::sync::personal::reconcile_github_token(&blob.github_token).await?;
    if blob.device_node_ids.is_empty() {
        crate::domain::settings::repository::set_personal_blob_version(pool, restored_version)
            .await?;
    } else {
        crate::domain::teams::sync::peers::PersonalPeerRepository::new(pool.clone())
            .replace_snapshot(&blob.device_node_ids, restored_version)
            .await
            .map_err(|error| IdentityError::Blob(error.to_string()))?;
    }

    Ok(blob)
}

/// Prepares the user blob JSON for export (includes local teams backup).
pub async fn prepare_export_blob(pool: &SqlitePool) -> Result<String> {
    if !has_user_blob(pool).await? {
        return Err(IdentityError::Blob("User blob does not exist".into()));
    }

    let (private_key, public_key) = require_keypair()?;

    let mut current_blob = get_user_blob(pool).await?;

    let team_service = TeamService::with_key(pool.clone(), private_key.clone());
    let local_teams = team_service
        .export_local_teams_for_blob()
        .await
        .map_err(|e| IdentityError::Blob(e.to_string()))?;
    current_blob.local_teams = local_teams;

    let team_repo = crate::domain::teams::repository::TeamRepository::new(pool.clone());
    current_blob.current_team_id = team_repo
        .get_current_team_id()
        .await
        .map_err(|e| IdentityError::Blob(e.to_string()))?;

    let personal_peer_repo =
        crate::domain::teams::sync::peers::PersonalPeerRepository::new(pool.clone());
    current_blob.device_node_ids = personal_peer_repo
        .node_ids()
        .await
        .map_err(|e| IdentityError::Blob(e.to_string()))?;

    // Propagate DB errors: silently exporting version 0 on a transient failure
    // would let a later import clobber a higher real version.
    current_blob.personal_blob_version =
        crate::domain::settings::repository::get_personal_blob_version(pool)
            .await
            .map_err(|e| IdentityError::Blob(e.to_string()))?;

    current_blob.github_token = crate::domain::github::service::get_token().await?;

    log::info!(
        "[Blob] Exporting blob: personal_blob_version={}, {} team(s), {} device(s)",
        current_blob.personal_blob_version,
        current_blob.local_teams.len(),
        current_blob.device_node_ids.len()
    );

    current_blob.touch();
    let encrypted = encrypt_blob(&current_blob, &public_key)?;

    let export_file = UserBlobFile {
        data: BASE64.encode(&encrypted),
    };

    serde_json::to_string_pretty(&export_file)
        .map_err(|e| IdentityError::Blob(format!("Failed to serialize: {}", e)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::identity::service as identity_service;

    #[test]
    fn invalid_recovery_or_a_refused_write_keeps_the_saved_identity() {
        let _guard = crate::infra::keychain::test_support::setup_mock_keychain();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let pool = sqlx::sqlite::SqlitePoolOptions::new()
                    .max_connections(1)
                    .connect("sqlite::memory:")
                    .await
                    .unwrap();
                let original = identity_service::test_keypair();
                let candidate = identity_service::test_keypair();
                identity_service::save_private_key_async(&original.private_key)
                    .await
                    .unwrap();
                let data = encrypt_blob(&UserBlob::new(), &original.public_key).unwrap();
                assert!(
                    import_and_restore(&data, &candidate.private_key, &pool)
                        .await
                        .is_err()
                );
                let check_identity = || {
                    let key = identity_service::require_private_key().unwrap();
                    assert_eq!(
                        identity_service::derive_public_key(&key).unwrap(),
                        original.public_key
                    );
                };
                check_identity();
                // The candidate now decrypts the backup but this database has no user_blob table.
                let data = encrypt_blob(&UserBlob::new(), &candidate.public_key).unwrap();
                assert!(
                    import_and_restore(&data, &candidate.private_key, &pool)
                        .await
                        .is_err()
                );
                check_identity();
                // A deferred reference fails at COMMIT, after the keychain write.
                sqlx::query("CREATE TABLE owners (id INTEGER PRIMARY KEY)")
                    .execute(&pool)
                    .await
                    .unwrap();
                sqlx::query(
                    "CREATE TABLE user_blob (
                    id INTEGER PRIMARY KEY REFERENCES owners(id) DEFERRABLE INITIALLY DEFERRED,
                    encrypted_data BLOB NOT NULL, created_at TEXT, updated_at TEXT)",
                )
                .execute(&pool)
                .await
                .unwrap();
                assert!(
                    import_and_restore(&data, &candidate.private_key, &pool)
                        .await
                        .is_err()
                );
                check_identity();
            });
    }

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
            current_team_id: None,
            device_node_ids: Vec::new(),
            personal_blob_version: 0,
            github_token: None,
            created_at: 1234567890,
            updated_at: 1234567890,
        };

        let json = serde_json::to_string(&blob).unwrap();
        let parsed: UserBlob = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.local_teams.len(), 0);
        assert_eq!(parsed.created_at, blob.created_at);
        assert_eq!(parsed.updated_at, blob.updated_at);
        assert!(parsed.current_team_id.is_none());
        assert!(parsed.github_token.is_none());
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

    #[test]
    fn test_blob_serialization_with_teams() {
        use crate::domain::blob::model::{LocalTeamBackup, PeerBackup};

        let blob = UserBlob {
            local_teams: vec![LocalTeamBackup {
                id: "team-1".to_string(),
                encrypted_blob: "encrypted-data".to_string(),
                trusted_genesis_hash: "genesis-hash".to_string(),
                peers: vec![PeerBackup {
                    node_id: "node-abc".to_string(),
                }],
                created_at: "2025-01-01T00:00:00Z".to_string(),
                updated_at: "2025-01-02T00:00:00Z".to_string(),
            }],
            current_team_id: Some("team-1".to_string()),
            device_node_ids: Vec::new(),
            personal_blob_version: 0,
            github_token: None,
            created_at: 1234567890,
            updated_at: 1234567890,
        };

        let json = serde_json::to_string(&blob).unwrap();
        let parsed: UserBlob = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.local_teams.len(), 1);
        let team = &parsed.local_teams[0];
        assert_eq!(team.id, "team-1");
        assert_eq!(team.encrypted_blob, "encrypted-data");
        assert_eq!(team.trusted_genesis_hash, "genesis-hash");
        assert_eq!(team.peers.len(), 1);
        assert_eq!(team.peers[0].node_id, "node-abc");
        assert_eq!(parsed.current_team_id.as_deref(), Some("team-1"));
    }

    #[test]
    fn test_blob_serialization_with_current_team_id() {
        let blob = UserBlob {
            local_teams: Vec::new(),
            current_team_id: Some("my-team-id".to_string()),
            device_node_ids: Vec::new(),
            personal_blob_version: 0,
            github_token: None,
            created_at: 100,
            updated_at: 200,
        };

        let json = serde_json::to_string(&blob).unwrap();
        let parsed: UserBlob = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.current_team_id.as_deref(), Some("my-team-id"));
    }

    #[test]
    fn test_encrypt_decrypt_with_teams() {
        use crate::domain::blob::model::{LocalTeamBackup, PeerBackup};

        let keypair = identity_service::test_keypair();

        let blob = UserBlob {
            local_teams: vec![LocalTeamBackup {
                id: "team-1".to_string(),
                encrypted_blob: "some-encrypted-data".to_string(),
                trusted_genesis_hash: "genesis-123".to_string(),
                peers: vec![PeerBackup {
                    node_id: "peer-node".to_string(),
                }],
                created_at: "2025-01-01T00:00:00Z".to_string(),
                updated_at: "2025-01-01T00:00:00Z".to_string(),
            }],
            current_team_id: Some("team-1".to_string()),
            device_node_ids: Vec::new(),
            personal_blob_version: 0,
            github_token: None,
            created_at: 100,
            updated_at: 200,
        };

        let encrypted = encrypt_blob(&blob, &keypair.public_key).unwrap();
        let decrypted = decrypt_blob(&encrypted, &keypair.private_key).unwrap();

        assert_eq!(decrypted.local_teams.len(), 1);
        assert_eq!(
            decrypted.local_teams[0].encrypted_blob,
            "some-encrypted-data"
        );
        assert_eq!(decrypted.local_teams[0].peers.len(), 1);
        assert_eq!(decrypted.local_teams[0].peers[0].node_id, "peer-node");
        assert_eq!(decrypted.current_team_id.as_deref(), Some("team-1"));
    }
}
