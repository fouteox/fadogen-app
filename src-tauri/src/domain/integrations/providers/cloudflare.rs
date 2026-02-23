//! Cloudflare credential validation and R2 token provisioning.

use super::{api_client, send_validated};
use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::domain::integrations::error::{IntegrationError, Result};
use crate::domain::integrations::model::IntegrationType;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

const CF_API_BASE: &str = IntegrationType::CLOUDFLARE_API_BASE;

fn build_cf_request(
    client: &crate::infra::http::reqwest::Client,
    url: &str,
    email: &str,
    api_key: &str,
) -> crate::infra::http::reqwest::RequestBuilder {
    client
        .get(url)
        .header("X-Auth-Email", email)
        .header("X-Auth-Key", api_key)
}

pub async fn validate(
    creds: &IntegrationCredentials,
    is_edit: bool,
) -> Result<IntegrationCredentials> {
    let (email, global_api_key, r2_access_key_id, _) = creds.as_cloudflare_auth()?;

    let client = api_client().map_err(|e| IntegrationError::Validation(e.to_string()))?;

    // Validate main credentials via zones endpoint
    let url = format!("{CF_API_BASE}/zones?status=active&per_page=1");
    send_validated(
        build_cf_request(&client, &url, email, global_api_key),
        "Cloudflare credential validation",
    )
    .await
    .map_err(|e| IntegrationError::Validation(e.to_string()))?;

    // If editing and R2 keys already exist, keep them as-is
    if is_edit && r2_access_key_id.is_some() {
        return Ok(creds.clone());
    }

    // Create R2 API token
    match create_r2_token(&client, email, global_api_key).await {
        Ok((access_key_id, secret_access_key)) => Ok(IntegrationCredentials::CloudflareAuth {
            email: email.to_owned(),
            global_api_key: global_api_key.to_owned(),
            r2_access_key_id: Some(access_key_id),
            r2_secret_access_key: Some(secret_access_key),
        }),
        Err(e) => {
            log::warn!("[Cloudflare] R2 token creation failed (non-fatal): {e}");
            Ok(IntegrationCredentials::CloudflareAuth {
                email: email.to_owned(),
                global_api_key: global_api_key.to_owned(),
                r2_access_key_id: None,
                r2_secret_access_key: None,
            })
        }
    }
}

#[derive(Deserialize)]
struct CfApiResponse<T> {
    result: T,
    success: bool,
}

#[derive(Deserialize)]
struct CfAccount {
    id: String,
}

#[derive(Deserialize)]
struct CfPermissionGroup {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct CfToken {
    value: String,
    id: String,
}

async fn cf_api_request<T: DeserializeOwned>(
    request: crate::infra::http::reqwest::RequestBuilder,
    context: &str,
) -> Result<T> {
    let resp = request
        .send()
        .await
        .map_err(|e| IntegrationError::Validation(format!("Cloudflare {context}: {e}")))?;
    if !resp.status().is_success() {
        return Err(IntegrationError::Validation(format!(
            "Cloudflare {context}: HTTP {}",
            resp.status()
        )));
    }
    let response: CfApiResponse<T> = resp
        .json()
        .await
        .map_err(|e| IntegrationError::Validation(format!("Cloudflare {context} parse: {e}")))?;
    if !response.success {
        return Err(IntegrationError::Validation(format!(
            "Cloudflare {context}: API returned success=false"
        )));
    }
    Ok(response.result)
}

async fn create_r2_token(
    client: &crate::infra::http::reqwest::Client,
    email: &str,
    api_key: &str,
) -> Result<(String, String)> {
    // 1. Get account ID
    let accounts_url = format!("{CF_API_BASE}/accounts");
    let accounts: Vec<CfAccount> = cf_api_request(
        build_cf_request(client, &accounts_url, email, api_key),
        "fetch accounts",
    )
    .await?;

    if accounts.is_empty() {
        return Err(IntegrationError::Validation(
            "No Cloudflare accounts found".into(),
        ));
    }
    let account_id = &accounts[0].id;

    // 2. Get permission groups to find "Workers R2 Storage Write"
    let groups_url = format!("{CF_API_BASE}/user/tokens/permission_groups");
    let groups: Vec<CfPermissionGroup> = cf_api_request(
        build_cf_request(client, &groups_url, email, api_key),
        "fetch permission groups",
    )
    .await?;

    let r2_group = groups
        .iter()
        .find(|g| g.name == "Workers R2 Storage Write")
        .ok_or_else(|| {
            IntegrationError::Validation("R2 Storage Write permission group not found".into())
        })?;

    // 3. Create API token with R2 permissions
    let token_body = serde_json::json!({
        "name": "Spin R2 Backup Token",
        "policies": [{
            "effect": "allow",
            "permission_groups": [{"id": r2_group.id}],
            "resources": {
                format!("com.cloudflare.api.account.{account_id}"): "*"
            }
        }]
    });

    let token_url = format!("{CF_API_BASE}/user/tokens");
    let token: CfToken = cf_api_request(
        client
            .post(&token_url)
            .header("X-Auth-Email", email)
            .header("X-Auth-Key", api_key)
            .json(&token_body),
        "create R2 token",
    )
    .await?;

    // Access key = token ID, secret = SHA256(token value)
    let secret = hex::encode(Sha256::digest(token.value.as_bytes()));

    Ok((token.id, secret))
}
