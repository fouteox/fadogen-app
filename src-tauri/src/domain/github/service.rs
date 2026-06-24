//! GitHub token storage and validation via OS keychain.

use crate::infra::error::Result;
use crate::infra::http::{api_client, send_validated};
use crate::infra::keychain;

const GITHUB_TOKEN_KEY: &str = "github_token";
const GITHUB_API_USER: &str = "https://api.github.com/user";

/// Validates the token against the GitHub API, then stores it in the keychain.
pub async fn save_token(token: &str) -> Result<()> {
    validate_token(token).await?;
    keychain::set_credential_async(GITHUB_TOKEN_KEY, token.to_string()).await
}

/// Retrieves the stored GitHub token, or `None` if not configured.
pub async fn get_token() -> Result<Option<String>> {
    keychain::get_credential_async(GITHUB_TOKEN_KEY).await
}

/// Returns whether a GitHub token is stored in the keychain.
pub async fn has_token() -> Result<bool> {
    keychain::has_credential_async(GITHUB_TOKEN_KEY).await
}

/// Deletes the stored GitHub token from the keychain.
pub async fn delete_token() -> Result<()> {
    keychain::delete_credential_async(GITHUB_TOKEN_KEY).await
}

/// Stores a GitHub token in the keychain without API validation.
/// Used by P2P sync where the token was already validated on the sending device.
pub async fn store_token(token: &str) -> Result<()> {
    keychain::set_credential_async(GITHUB_TOKEN_KEY, token.to_string()).await
}

/// Validates a GitHub PAT by calling `GET /user`.
async fn validate_token(token: &str) -> Result<()> {
    let client = api_client()?;
    send_validated(
        client.get(GITHUB_API_USER).bearer_auth(token),
        "GitHub token validation",
    )
    .await?;
    Ok(())
}
