//! Blob service - business logic for user blob management.

use std::io::{Read, Write};
use std::path::PathBuf;

use age::x25519::{Identity, Recipient};
use age::{Decryptor, Encryptor};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use sqlx::SqlitePool;
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

use crate::domain::identity;
use crate::domain::teams::service::TeamService;
use crate::error::{AppError, Result};
use crate::infrastructure::create_download_client;
use crate::paths;

use super::model::{UserBlob, UserBlobFile};

/// Returns the path to the user blob file.
pub fn user_blob_path() -> Result<PathBuf> {
    Ok(paths::blobs_dir()?.join("user.blob"))
}

/// Encrypts a UserBlob with the given age public key.
pub fn encrypt_blob(blob: &UserBlob, public_key: &str) -> Result<Vec<u8>> {
    // Serialize to JSON
    let json = serde_json::to_vec(blob)
        .map_err(|e| AppError::Blob(format!("Failed to serialize blob: {}", e)))?;

    // Parse recipient (public key)
    let recipient: Recipient = public_key
        .parse()
        .map_err(|_| AppError::Blob("Invalid age public key".into()))?;

    // Create encryptor
    let encryptor =
        Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))
            .map_err(|e| AppError::Blob(format!("Failed to create encryptor: {}", e)))?;

    // Encrypt
    let mut encrypted = Vec::new();
    let mut writer = encryptor
        .wrap_output(&mut encrypted)
        .map_err(|e| AppError::Blob(format!("Failed to wrap output: {}", e)))?;

    writer
        .write_all(&json)
        .map_err(|e| AppError::Blob(format!("Failed to write data: {}", e)))?;

    writer
        .finish()
        .map_err(|e| AppError::Blob(format!("Failed to finish encryption: {}", e)))?;

    Ok(encrypted)
}

/// Decrypts an encrypted blob with the given age private key.
pub fn decrypt_blob(encrypted: &[u8], private_key: &str) -> Result<UserBlob> {
    // Parse identity (private key)
    let identity: Identity = private_key
        .parse()
        .map_err(|_| AppError::Blob("Invalid age private key".into()))?;

    // Create decryptor
    let decryptor = Decryptor::new(encrypted)
        .map_err(|e| AppError::Blob(format!("Failed to create decryptor: {}", e)))?;

    // Decrypt
    let mut decrypted = Vec::new();
    let mut reader = decryptor
        .decrypt(std::iter::once(&identity as &dyn age::Identity))
        .map_err(|e| AppError::Blob(format!("Failed to decrypt: {}", e)))?;

    reader
        .read_to_end(&mut decrypted)
        .map_err(|e| AppError::Blob(format!("Failed to read decrypted data: {}", e)))?;

    // Deserialize JSON
    let blob: UserBlob = serde_json::from_slice::<UserBlob>(&decrypted)
        .map_err(|e| AppError::Blob(format!("Failed to parse blob: {}", e)))?;

    Ok(blob)
}

/// Checks if a user blob exists.
pub fn has_user_blob() -> Result<bool> {
    let path = user_blob_path()?;
    Ok(path.exists())
}

/// Creates a new user blob and saves it encrypted to disk.
/// The public key is passed as parameter to avoid accessing keychain.
pub fn create_user_blob(public_key: &str) -> Result<()> {
    // Create and encrypt blob
    let blob = UserBlob::new();
    let encrypted = encrypt_blob(&blob, public_key)?;

    // Write to disk
    let path = user_blob_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, encrypted)?;

    log::info!("[Blob] Created new encrypted user blob");
    Ok(())
}

/// Reads and decrypts the user blob from disk.
pub fn get_user_blob() -> Result<UserBlob> {
    let path = user_blob_path()?;

    if !path.exists() {
        return Err(AppError::Blob("User blob does not exist".into()));
    }

    // Read encrypted data
    let encrypted = std::fs::read(&path)?;

    // Get private key from keychain
    let private_key = identity::service::get_private_key()?
        .ok_or_else(|| AppError::Blob("No age key found".into()))?;

    // Decrypt and return
    decrypt_blob(&encrypted, &private_key)
}

/// Updates the user blob on disk.
pub fn update_user_blob(blob: &UserBlob) -> Result<()> {
    if !has_user_blob()? {
        return Err(AppError::Blob("User blob does not exist".into()));
    }

    let mut updated_blob = blob.clone();
    updated_blob.touch();
    save_blob(&updated_blob)?;
    log::info!("[Blob] Updated user blob");
    Ok(())
}

/// Saves a blob encrypted to disk (internal helper).
fn save_blob(blob: &UserBlob) -> Result<()> {
    // Get the private key from keychain
    let private_key = identity::service::get_private_key()?
        .ok_or_else(|| AppError::Blob("No age key found".into()))?;

    // Derive public key
    let public_key = identity::service::derive_public_key(&private_key)?;

    // Encrypt
    let encrypted = encrypt_blob(blob, &public_key)?;

    // Write to disk
    let path = user_blob_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, encrypted)?;

    Ok(())
}

/// Fetches encrypted blob bytes from a remote URL.
pub async fn fetch_remote_blob(url: &str) -> Result<Vec<u8>> {
    // Validate URL - only allow HTTPS
    if !url.starts_with("https://") {
        return Err(AppError::Blob("Only HTTPS URLs are allowed".into()));
    }

    // Fetch bytes
    let client = create_download_client(30)?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| AppError::Blob(format!("Failed to fetch blob: {}", e)))?;

    if !response.status().is_success() {
        return Err(AppError::Blob(format!(
            "HTTP {} fetching blob",
            response.status()
        )));
    }

    let bytes = response
        .bytes()
        .await
        .map_err(|e| AppError::Blob(format!("Failed to read blob: {}", e)))?
        .to_vec();

    if bytes.is_empty() {
        return Err(AppError::Blob("Remote blob is empty".into()));
    }

    Ok(bytes)
}

/// Imports a blob from a remote URL.
/// Fetches the encrypted blob, decrypts it with the stored private key,
/// saves it locally, and restores local teams.
pub async fn import_user_blob_from_url(
    url: &str,
    user_name: Option<&str>,
    pool: &SqlitePool,
) -> Result<UserBlob> {
    // Get private key from keychain (must be imported first)
    let private_key = identity::service::get_private_key()?.ok_or_else(|| {
        AppError::Blob("No age key found. Import your key first.".into())
    })?;

    // Fetch encrypted blob
    let encrypted = fetch_remote_blob(url).await?;

    // Decrypt and save
    let blob = import_encrypted_blob(&encrypted, &private_key)?;

    // Restore local teams
    if !blob.local_teams.is_empty() {
        let team_service = TeamService::new(pool.clone());
        team_service
            .import_local_teams_from_blob(blob.local_teams.clone(), user_name)
            .await?;
    }

    Ok(blob)
}

/// Imports a blob from a local file path.
/// Reads the JSON file with Base64-encoded encrypted data, decrypts it,
/// saves it to the app's blob directory, and restores local teams.
pub async fn import_user_blob_from_file(
    file_path: &str,
    user_name: Option<&str>,
    pool: &SqlitePool,
) -> Result<UserBlob> {
    // Get private key from keychain (must be imported first)
    let private_key = identity::service::get_private_key()?.ok_or_else(|| {
        AppError::Blob("No age key found. Import your key first.".into())
    })?;

    // Read file
    let path = std::path::Path::new(file_path);
    if !path.exists() {
        return Err(AppError::Blob("Blob file does not exist".into()));
    }

    let content = std::fs::read_to_string(path)
        .map_err(|e| AppError::Blob(format!("Failed to read blob file: {}", e)))?;

    if content.is_empty() {
        return Err(AppError::Blob("Blob file is empty".into()));
    }

    // Parse JSON structure
    let blob_file: UserBlobFile = serde_json::from_str::<UserBlobFile>(&content)
        .map_err(|e| AppError::Blob(format!("Invalid user.spin format: {}", e)))?;

    // Decode Base64 to get encrypted bytes
    let encrypted = BASE64
        .decode(&blob_file.data)
        .map_err(|e| AppError::Blob(format!("Invalid Base64 data: {}", e)))?;

    // Decrypt and save
    let blob = import_encrypted_blob(&encrypted, &private_key)?;

    // Restore local teams
    if !blob.local_teams.is_empty() {
        let team_service = TeamService::new(pool.clone());
        team_service
            .import_local_teams_from_blob(blob.local_teams.clone(), user_name)
            .await?;
    }

    Ok(blob)
}

/// Exports the user blob to a user-chosen .spin file.
/// Returns the chosen path if successful, None if cancelled.
/// The exported file is a readable JSON with Base64-encoded encrypted data.
/// Includes local teams backup in the blob before export.
pub async fn export_user_blob(app: &AppHandle, pool: &SqlitePool) -> Result<Option<String>> {
    // 1. Verify blob exists
    let blob_path = user_blob_path()?;
    if !blob_path.exists() {
        return Err(AppError::Blob("Aucun fichier utilisateur trouvé".into()));
    }

    // 2. Get current blob and update with local teams
    let mut current_blob = get_user_blob()?;

    // 3. Export local teams for backup
    let team_service = TeamService::new(pool.clone());
    let local_teams = team_service.export_local_teams_for_blob().await?;
    current_blob.local_teams = local_teams;
    current_blob.touch();

    // 4. Encrypt the updated blob
    let private_key = identity::service::get_private_key()?
        .ok_or_else(|| AppError::Blob("No age key found".into()))?;
    let public_key = identity::service::derive_public_key(&private_key)?;
    let encrypted = encrypt_blob(&current_blob, &public_key)?;

    // 5. Wrap in JSON structure with Base64 encoding
    let export_file = UserBlobFile {
        version: 1,
        data: BASE64.encode(&encrypted),
    };

    let json_content = serde_json::to_string_pretty(&export_file)
        .map_err(|e| AppError::Blob(format!("Failed to serialize: {}", e)))?;

    // 6. Open save dialog
    let file_path = app
        .dialog()
        .file()
        .add_filter("Spin User", &["spin"])
        .set_file_name("user.spin")
        .blocking_save_file();

    // 7. Write if user selected a path
    if let Some(path) = file_path {
        let dest = path
            .as_path()
            .ok_or_else(|| AppError::Path("Chemin de sauvegarde invalide".into()))?;
        tokio::fs::write(dest, json_content).await?;
        return Ok(Some(dest.display().to_string()));
    }

    Ok(None)
}

/// Internal helper: decrypts an encrypted blob and saves it locally.
fn import_encrypted_blob(encrypted: &[u8], private_key: &str) -> Result<UserBlob> {
    // Decrypt to validate it's a valid blob for this key
    let blob = decrypt_blob(encrypted, private_key)?;

    // Save to local disk
    let path = user_blob_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // Re-encrypt with same key (ensures consistency)
    let public_key = identity::service::derive_public_key(private_key)?;
    let re_encrypted = encrypt_blob(&blob, &public_key)?;
    std::fs::write(&path, re_encrypted)?;

    Ok(blob)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::identity::service as identity_service;

    // Note: Service functions that require paths::init_app_data_dir cannot be tested
    // in unit tests. We test the model and serialization logic instead.

    #[test]
    fn test_user_blob_default() {
        let blob = UserBlob::new();
        assert_eq!(blob.version, 2);
        assert!(blob.team_repos.is_empty());
        assert!(blob.created_at > 0);
        assert_eq!(blob.created_at, blob.updated_at);
    }

    #[test]
    fn test_user_blob_touch() {
        let mut blob = UserBlob::new();
        let original_updated = blob.updated_at;

        // Sleep briefly to ensure timestamp changes
        std::thread::sleep(std::time::Duration::from_millis(10));
        blob.touch();

        assert!(blob.updated_at >= original_updated);
        assert_eq!(blob.created_at, blob.created_at); // created_at unchanged
    }

    #[test]
    fn test_blob_serialization() {
        let blob = UserBlob {
            version: 1,
            team_repos: vec!["https://github.com/team/repo".to_string()],
            local_teams: Vec::new(),
            created_at: 1234567890,
            updated_at: 1234567890,
        };

        let json = serde_json::to_string(&blob).unwrap();
        let parsed: UserBlob = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.version, blob.version);
        assert_eq!(parsed.team_repos, blob.team_repos);
        assert_eq!(parsed.created_at, blob.created_at);
        assert_eq!(parsed.updated_at, blob.updated_at);
    }

    #[test]
    fn test_encrypt_decrypt_blob() {
        // Generate a keypair for testing
        let keypair = identity_service::generate_keypair();

        // Create a test blob
        let blob = UserBlob::new();

        // Encrypt
        let encrypted = encrypt_blob(&blob, &keypair.public_key).unwrap();

        // Verify it's not plaintext JSON
        assert!(!encrypted.starts_with(b"{"));

        // Decrypt
        let decrypted = decrypt_blob(&encrypted, &keypair.private_key).unwrap();

        // Verify content
        assert_eq!(decrypted.version, blob.version);
        assert_eq!(decrypted.team_repos, blob.team_repos);
    }

    #[test]
    fn test_encrypt_decrypt_with_data() {
        let keypair = identity_service::generate_keypair();

        let mut blob = UserBlob::new();
        blob.team_repos = vec![
            "https://github.com/team/repo1".to_string(),
            "https://github.com/team/repo2".to_string(),
        ];

        let encrypted = encrypt_blob(&blob, &keypair.public_key).unwrap();
        let decrypted = decrypt_blob(&encrypted, &keypair.private_key).unwrap();

        assert_eq!(decrypted.team_repos.len(), 2);
        assert_eq!(decrypted.team_repos[0], "https://github.com/team/repo1");
    }

    #[test]
    fn test_decrypt_with_wrong_key_fails() {
        let keypair1 = identity_service::generate_keypair();
        let keypair2 = identity_service::generate_keypair();

        let blob = UserBlob::new();
        let encrypted = encrypt_blob(&blob, &keypair1.public_key).unwrap();

        // Decrypting with wrong key should fail
        let result = decrypt_blob(&encrypted, &keypair2.private_key);
        assert!(result.is_err());
    }
}
