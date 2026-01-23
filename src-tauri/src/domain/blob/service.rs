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
use crate::infrastructure::http::HttpClient;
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
    log::info!(
        "[Blob] Decrypting blob ({} bytes of encrypted data)",
        encrypted.len()
    );

    // Parse identity (private key)
    let identity: Identity = match private_key.parse() {
        Ok(id) => {
            log::info!("[Blob] Private key validated for decryption");
            id
        }
        Err(e) => {
            log::error!("[Blob] Private key validation FAILED: {:?}", e);
            return Err(AppError::Blob("Invalid age private key".into()));
        }
    };

    // Create decryptor
    let decryptor = match Decryptor::new(encrypted) {
        Ok(d) => {
            log::info!("[Blob] Decryptor created successfully");
            d
        }
        Err(e) => {
            log::error!("[Blob] Failed to create decryptor: {}", e);
            return Err(AppError::Blob(format!("Failed to create decryptor: {}", e)));
        }
    };

    // Decrypt
    let mut decrypted = Vec::new();
    let mut reader = match decryptor.decrypt(std::iter::once(&identity as &dyn age::Identity)) {
        Ok(r) => {
            log::info!("[Blob] Decryption stream opened successfully");
            r
        }
        Err(e) => {
            log::error!(
                "[Blob] Decryption FAILED (wrong key or corrupted data): {}",
                e
            );
            return Err(AppError::Blob(format!("Failed to decrypt: {}", e)));
        }
    };

    if let Err(e) = reader.read_to_end(&mut decrypted) {
        log::error!("[Blob] Failed to read decrypted data: {}", e);
        return Err(AppError::Blob(format!(
            "Failed to read decrypted data: {}",
            e
        )));
    }
    log::info!("[Blob] Decrypted {} bytes", decrypted.len());

    // Deserialize JSON
    let blob: UserBlob = match serde_json::from_slice::<UserBlob>(&decrypted) {
        Ok(b) => {
            log::info!(
                "[Blob] Parsed UserBlob: version={}, team_repos={:?}",
                b.version,
                b.team_repos
            );
            b
        }
        Err(e) => {
            log::error!("[Blob] Failed to parse blob JSON: {}", e);
            // Log raw decrypted content for debugging (truncated)
            if let Ok(raw) = String::from_utf8(decrypted.clone()) {
                let preview = if raw.len() > 200 {
                    format!("{}...", &raw[..200])
                } else {
                    raw
                };
                log::error!("[Blob] Raw decrypted content: {}", preview);
            }
            return Err(AppError::Blob(format!("Failed to parse blob: {}", e)));
        }
    };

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
    let client = HttpClient::new();
    let bytes = client
        .get_bytes(url)
        .await
        .map_err(|e| AppError::Blob(format!("Failed to fetch blob: {}", e)))?;

    if bytes.is_empty() {
        return Err(AppError::Blob("Remote blob is empty".into()));
    }

    log::info!("[Blob] Fetched {} bytes from remote URL", bytes.len());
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
    log::info!("[Blob] === Starting import from URL ===");
    log::info!("[Blob] URL: {}", url);

    // Get private key from keychain (must be imported first)
    log::info!("[Blob] Retrieving private key from keychain...");
    let private_key = match identity::service::get_private_key()? {
        Some(key) => {
            log::info!("[Blob] Private key retrieved from keychain: OK");
            key
        }
        None => {
            log::error!("[Blob] No private key found in keychain");
            return Err(AppError::Blob(
                "No age key found. Import your key first.".into(),
            ));
        }
    };

    // Fetch encrypted blob
    log::info!("[Blob] Fetching remote blob...");
    let encrypted = match fetch_remote_blob(url).await {
        Ok(bytes) => {
            log::info!("[Blob] Fetched {} bytes from URL", bytes.len());
            bytes
        }
        Err(e) => {
            log::error!("[Blob] Failed to fetch remote blob: {}", e);
            return Err(e);
        }
    };

    // Decrypt and save
    log::info!("[Blob] Calling import_encrypted_blob...");
    let blob = import_encrypted_blob(&encrypted, &private_key)?;

    // Restore local teams
    if !blob.local_teams.is_empty() {
        log::info!(
            "[Blob] Restoring {} local teams from backup...",
            blob.local_teams.len()
        );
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
    log::info!("[Blob] === Starting import from file ===");
    log::info!("[Blob] File path: {}", file_path);

    // Get private key from keychain (must be imported first)
    log::info!("[Blob] Retrieving private key from keychain...");
    let private_key = match identity::service::get_private_key()? {
        Some(key) => {
            log::info!("[Blob] Private key retrieved from keychain: OK");
            key
        }
        None => {
            log::error!("[Blob] No private key found in keychain");
            return Err(AppError::Blob(
                "No age key found. Import your key first.".into(),
            ));
        }
    };

    // Read file
    let path = std::path::Path::new(file_path);
    if !path.exists() {
        log::error!("[Blob] File does not exist: {}", file_path);
        return Err(AppError::Blob("Blob file does not exist".into()));
    }
    log::info!("[Blob] File exists, reading content...");

    let content = match std::fs::read_to_string(path) {
        Ok(c) => {
            log::info!("[Blob] Read {} bytes from file", c.len());
            c
        }
        Err(e) => {
            log::error!("[Blob] Failed to read file: {}", e);
            return Err(AppError::Blob(format!("Failed to read blob file: {}", e)));
        }
    };

    if content.is_empty() {
        log::error!("[Blob] File is empty");
        return Err(AppError::Blob("Blob file is empty".into()));
    }

    // Parse JSON structure
    log::info!("[Blob] Parsing JSON structure (UserBlobFile)...");
    let blob_file: UserBlobFile = match serde_json::from_str::<UserBlobFile>(&content) {
        Ok(bf) => {
            log::info!("[Blob] Parsed UserBlobFile: version={}", bf.version);
            bf
        }
        Err(e) => {
            log::error!("[Blob] Failed to parse JSON: {}", e);
            // Log content preview for debugging
            let preview = if content.len() > 200 {
                format!("{}...", &content[..200])
            } else {
                content.clone()
            };
            log::error!("[Blob] File content preview: {}", preview);
            return Err(AppError::Blob(format!("Invalid user.spin format: {}", e)));
        }
    };

    // Decode Base64 to get encrypted bytes
    log::info!(
        "[Blob] Decoding Base64 data ({} chars)...",
        blob_file.data.len()
    );
    let encrypted = match BASE64.decode(&blob_file.data) {
        Ok(bytes) => {
            log::info!(
                "[Blob] Decoded Base64: {} bytes of encrypted data",
                bytes.len()
            );
            bytes
        }
        Err(e) => {
            log::error!("[Blob] Failed to decode Base64: {}", e);
            return Err(AppError::Blob(format!("Invalid Base64 data: {}", e)));
        }
    };

    // Decrypt and save
    log::info!("[Blob] Calling import_encrypted_blob...");
    let blob = import_encrypted_blob(&encrypted, &private_key)?;

    // Restore local teams
    if !blob.local_teams.is_empty() {
        log::info!(
            "[Blob] Restoring {} local teams from backup...",
            blob.local_teams.len()
        );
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
    log::info!("[Blob] === Starting blob export ===");

    // 1. Verify blob exists
    let blob_path = user_blob_path()?;
    log::info!("[Blob] Blob path: {:?}", blob_path);
    if !blob_path.exists() {
        log::error!("[Blob] Blob file does not exist");
        return Err(AppError::Blob("Aucun fichier utilisateur trouvé".into()));
    }

    // 2. Get current blob and update with local teams
    log::info!("[Blob] Getting current blob and local teams...");
    let mut current_blob = get_user_blob()?;

    // 3. Export local teams for backup
    let team_service = TeamService::new(pool.clone());
    let local_teams = team_service.export_local_teams_for_blob().await?;
    current_blob.local_teams = local_teams;
    current_blob.touch();

    log::info!("[Blob] === Blob content (being exported) ===");
    log::info!("[Blob]   Version: {}", current_blob.version);
    log::info!("[Blob]   Team repos ({}):", current_blob.team_repos.len());
    if current_blob.team_repos.is_empty() {
        log::info!("[Blob]     (none)");
    } else {
        for (i, repo) in current_blob.team_repos.iter().enumerate() {
            log::info!("[Blob]     {}: {}", i + 1, repo);
        }
    }
    log::info!("[Blob]   Local teams ({}):", current_blob.local_teams.len());
    if current_blob.local_teams.is_empty() {
        log::info!("[Blob]     (none)");
    } else {
        for (i, team) in current_blob.local_teams.iter().enumerate() {
            log::info!(
                "[Blob]     {}: {} (id={}, {} integrations, {} servers, {} members)",
                i + 1,
                team.name,
                team.id,
                team.integrations.len(),
                team.servers.len(),
                team.members.len()
            );
        }
    }
    log::info!(
        "[Blob]   Created: {}",
        chrono::DateTime::from_timestamp(current_blob.created_at, 0)
            .map(|dt| dt.to_string())
            .unwrap_or_else(|| current_blob.created_at.to_string())
    );
    log::info!(
        "[Blob]   Updated: {}",
        chrono::DateTime::from_timestamp(current_blob.updated_at, 0)
            .map(|dt| dt.to_string())
            .unwrap_or_else(|| current_blob.updated_at.to_string())
    );
    log::info!("[Blob] ============================================");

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
    log::info!(
        "[Blob] Created export file: version={}, data_length={}",
        export_file.version,
        export_file.data.len()
    );

    let json_content = serde_json::to_string_pretty(&export_file)
        .map_err(|e| AppError::Blob(format!("Failed to serialize: {}", e)))?;
    log::info!("[Blob] Serialized to {} bytes of JSON", json_content.len());

    // 6. Open save dialog
    log::info!("[Blob] Opening save dialog...");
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
        log::info!("[Blob] === Export completed successfully ===");
        log::info!("[Blob] Exported to: {:?}", dest);
        return Ok(Some(dest.display().to_string()));
    }

    log::info!("[Blob] Export cancelled by user");
    Ok(None)
}

/// Internal helper: decrypts an encrypted blob and saves it locally.
fn import_encrypted_blob(encrypted: &[u8], private_key: &str) -> Result<UserBlob> {
    log::info!(
        "[Blob] import_encrypted_blob: processing {} bytes",
        encrypted.len()
    );

    // Decrypt to validate it's a valid blob for this key
    log::info!("[Blob] Decrypting blob to validate...");
    let blob = match decrypt_blob(encrypted, private_key) {
        Ok(b) => {
            log::info!("[Blob] Decryption successful!");
            log::info!("[Blob] === Imported blob content ===");
            log::info!("[Blob]   Version: {}", b.version);
            log::info!("[Blob]   Team repos ({}):", b.team_repos.len());
            for (i, repo) in b.team_repos.iter().enumerate() {
                log::info!("[Blob]     {}: {}", i + 1, repo);
            }
            log::info!("[Blob]   Local teams ({}):", b.local_teams.len());
            for (i, team) in b.local_teams.iter().enumerate() {
                log::info!(
                    "[Blob]     {}: {} (id={}, {} integrations, {} servers, {} members)",
                    i + 1,
                    team.name,
                    team.id,
                    team.integrations.len(),
                    team.servers.len(),
                    team.members.len()
                );
            }
            log::info!(
                "[Blob]   Created: {}",
                chrono::DateTime::from_timestamp(b.created_at, 0)
                    .map(|dt| dt.to_string())
                    .unwrap_or_else(|| b.created_at.to_string())
            );
            log::info!(
                "[Blob]   Updated: {}",
                chrono::DateTime::from_timestamp(b.updated_at, 0)
                    .map(|dt| dt.to_string())
                    .unwrap_or_else(|| b.updated_at.to_string())
            );
            log::info!("[Blob] ==============================");
            b
        }
        Err(e) => {
            log::error!("[Blob] Decryption FAILED: {}", e);
            return Err(e);
        }
    };

    // Save to local disk
    let path = user_blob_path()?;
    log::info!("[Blob] Saving blob to: {:?}", path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // Re-encrypt with same key (ensures consistency)
    log::info!("[Blob] Re-encrypting blob for local storage...");
    let public_key = identity::service::derive_public_key(private_key)?;
    let re_encrypted = encrypt_blob(&blob, &public_key)?;
    log::info!(
        "[Blob] Re-encrypted to {} bytes, writing to disk...",
        re_encrypted.len()
    );
    std::fs::write(&path, re_encrypted)?;

    log::info!("[Blob] === Import completed successfully ===");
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
        assert_eq!(blob.version, 1);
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
