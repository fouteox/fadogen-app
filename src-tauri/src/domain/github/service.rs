//! GitHub token storage and validation via OS keychain.

use crate::error::Result;
use crate::infrastructure::http::{api_client as http_client, send_validated};
use crate::infrastructure::keychain;

const GITHUB_TOKEN_KEY: &str = "github_token";
const GITHUB_API_USER: &str = "https://api.github.com/user";

/// Validates the token against the GitHub API, then stores it in the keychain.
pub async fn save_token(token: &str) -> Result<()> {
    validate_token(token).await?;
    keychain::set_credential(GITHUB_TOKEN_KEY, token)
}

/// Retrieves the stored GitHub token, or `None` if not configured.
pub fn get_token() -> Result<Option<String>> {
    keychain::get_credential(GITHUB_TOKEN_KEY)
}

/// Returns whether a GitHub token is stored in the keychain.
pub fn has_token() -> Result<bool> {
    keychain::has_credential(GITHUB_TOKEN_KEY)
}

/// Deletes the stored GitHub token from the keychain.
pub fn delete_token() -> Result<()> {
    keychain::delete_credential(GITHUB_TOKEN_KEY)
}

/// Stores a GitHub token in the keychain without API validation.
/// Used by P2P sync where the token was already validated on the sending device.
pub fn store_token(token: &str) -> Result<()> {
    keychain::set_credential(GITHUB_TOKEN_KEY, token)
}

/// Validates a GitHub PAT by calling `GET /user`.
async fn validate_token(token: &str) -> Result<()> {
    let client = http_client()?;
    send_validated(
        client.get(GITHUB_API_USER).bearer_auth(token),
        "GitHub token validation",
    )
    .await?;
    Ok(())
}
