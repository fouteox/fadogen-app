//! Cloudflare API token auth + tunnel/DNS/zone operations.
//!
//! Authenticates with an account-owned **API token** (Bearer). Used for
//! zero-trust SSH provisioning: list zones, create a tunnel, point its ingress
//! at the target's local SSH, fetch the connector token, and manage the proxied
//! DNS record.

use super::api_client;
use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::domain::integrations::error::{IntegrationError, Result};
use crate::domain::integrations::model::IntegrationType;
use crate::domain::teams::model::ServerTunnel;
use crate::infra::http::reqwest;
use serde::Deserialize;
use serde::de::DeserializeOwned;

const CF_API_BASE: &str = IntegrationType::CLOUDFLARE_API_BASE;

/// Builds an authenticated Cloudflare request (API token, Bearer auth).
fn cf_req(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    token: &str,
) -> reqwest::RequestBuilder {
    client.request(method, url).bearer_auth(token)
}

/// Validates a Cloudflare API token by probing every permission group the tunnel
/// feature needs, so a token missing one is rejected **here** with a clear
/// message instead of failing mid-provisioning with an opaque 403.
///
/// Cloudflare exposes no permission-introspection endpoint (`tokens/verify`
/// returns only the token's status, never its scopes), so we probe with
/// read/list calls: each confirms the corresponding permission **group** is
/// granted — which catches the common setup mistake (a group left out entirely).
/// It can't distinguish Read from Edit (only an actual write could), so the
/// in-app guide spells out the Edit level.
pub async fn validate(creds: &IntegrationCredentials) -> Result<IntegrationCredentials> {
    let token = creds.as_bearer_token()?;
    let client = api_client()?;

    // Resolves the account — also confirms the token is valid and reaches it.
    let account_id = first_account_id(&client, token).await?;

    // Account · Cloudflare One Connector: cloudflared (tunnel create/manage).
    probe_permission(
        &client,
        &format!("{CF_API_BASE}/accounts/{account_id}/cfd_tunnel?per_page=1"),
        token,
        "Cloudflare One Connector: cloudflared",
    )
    .await?;

    // Zone · Zone : Read (list domains) — list_zones performs the GET /zones probe.
    let zones = list_zones(creds).await?;

    // Zone · DNS : Edit (proxied CNAME) — probed against a concrete zone.
    if let Some(zone) = zones.first() {
        probe_permission(
            &client,
            &format!("{CF_API_BASE}/zones/{}/dns_records?per_page=1", zone.id),
            token,
            "DNS",
        )
        .await?;
    }

    Ok(creds.clone())
}

/// Sends a read probe; a 403 means the token lacks `permission` (the common setup
/// mistake), surfaced clearly. Other non-success statuses surface as-is.
async fn probe_permission(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    permission: &str,
) -> Result<()> {
    let resp = cf_req(client, reqwest::Method::GET, url, token)
        .send()
        .await
        .map_err(|e| IntegrationError::Validation(format!("Cloudflare validation: {e}")))?;
    if resp.status().is_success() {
        Ok(())
    } else if resp.status().as_u16() == 403 {
        Err(IntegrationError::Validation(format!(
            "Token is missing the '{permission}' permission"
        )))
    } else {
        Err(IntegrationError::Validation(format!(
            "Cloudflare validation: HTTP {}",
            resp.status()
        )))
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

async fn cf_api_request<T: DeserializeOwned>(
    request: reqwest::RequestBuilder,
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

// ---- Cloudflare Tunnel & DNS (zero-trust SSH provisioning) ----

/// A DNS zone the integration can manage, for choosing the tunnel SSH hostname.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CloudflareZone {
    pub id: String,
    pub name: String,
}

/// Ids and token produced by materializing a tunnel, to persist on the server.
pub struct TunnelSetup {
    pub tunnel_id: String,
    pub tunnel_token: String,
    pub dns_record_id: String,
}

#[derive(Deserialize)]
struct CfZone {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct CfTunnel {
    id: String,
}

#[derive(Deserialize)]
struct CfDnsRecord {
    id: String,
}

/// Returns the first account id the token can access (the account that owns
/// tunnels). An account-owned token is scoped to a single account.
async fn first_account_id(client: &reqwest::Client, token: &str) -> Result<String> {
    let url = format!("{CF_API_BASE}/accounts");
    let accounts: Vec<CfAccount> = cf_api_request(
        cf_req(client, reqwest::Method::GET, &url, token),
        "fetch accounts",
    )
    .await?;
    accounts
        .into_iter()
        .next()
        .map(|a| a.id)
        .ok_or_else(|| IntegrationError::Validation("No Cloudflare accounts found".into()))
}

/// Lists the DNS zones available to the integration (for the UI to pick the SSH
/// hostname's zone). Paginates through every page and lists all statuses (a
/// domain pending NS verification must still be selectable), so the user sees
/// **all** their domains, not just the first active page.
pub async fn list_zones(creds: &IntegrationCredentials) -> Result<Vec<CloudflareZone>> {
    let token = creds.as_bearer_token()?;
    let client = api_client()?;

    const PER_PAGE: usize = 50;
    let mut zones = Vec::new();
    let mut page = 1;
    loop {
        let url = format!("{CF_API_BASE}/zones?per_page={PER_PAGE}&page={page}");
        let batch: Vec<CfZone> = cf_api_request(
            cf_req(&client, reqwest::Method::GET, &url, token),
            "list zones",
        )
        .await?;
        let full_page = batch.len() == PER_PAGE;
        zones.extend(batch.into_iter().map(|z| CloudflareZone {
            id: z.id,
            name: z.name,
        }));
        if !full_page {
            break;
        }
        page += 1;
    }
    Ok(zones)
}

/// Sets up a Cloudflare tunnel for SSH access to a server plus a proxied CNAME
/// pointing at it, returning the ids/token to persist. Mirrors the legacy app:
/// create the tunnel, point its ingress at `ssh://localhost:22`, fetch the
/// connector token, then create the DNS record — rolling the tunnel back if any
/// step after creation fails, so a retry starts clean.
pub async fn setup_tunnel_for_server(
    creds: &IntegrationCredentials,
    server_name: &str,
    zone_id: &str,
    zone_name: &str,
    ssh_subdomain: &str,
) -> Result<TunnelSetup> {
    let token = creds.as_bearer_token()?;
    let client = api_client()?;
    let account_id = first_account_id(&client, token).await?;

    let tunnel_id =
        create_tunnel(&client, &account_id, &tunnel_name_for(server_name), token).await?;

    let ssh_hostname = format!("{ssh_subdomain}.{zone_name}");
    let result = async {
        configure_ingress(&client, &account_id, &tunnel_id, &ssh_hostname, token).await?;
        let tunnel_token = get_tunnel_token(&client, &account_id, &tunnel_id, token).await?;
        ensure_no_dns_conflict(&client, zone_id, &ssh_hostname, token).await?;
        let cname_target = format!("{tunnel_id}.cfargotunnel.com");
        let dns_record_id =
            create_proxied_cname(&client, zone_id, ssh_subdomain, &cname_target, token).await?;
        Ok(TunnelSetup {
            tunnel_id: tunnel_id.clone(),
            tunnel_token,
            dns_record_id,
        })
    }
    .await;

    if result.is_err() {
        let _ = delete_tunnel(&client, &account_id, &tunnel_id, token).await;
    }
    result
}

/// Tears down a tunnel and its DNS record (best-effort), used on server delete.
pub async fn teardown_tunnel(creds: &IntegrationCredentials, tunnel: &ServerTunnel) -> Result<()> {
    let token = creds.as_bearer_token()?;
    let client = api_client()?;
    let account_id = first_account_id(&client, token).await?;

    if let Some(record_id) = &tunnel.dns_record_id {
        let _ = delete_dns_record(&client, &tunnel.zone_id, record_id, token).await;
    }
    if let Some(tunnel_id) = &tunnel.tunnel_id {
        delete_tunnel(&client, &account_id, tunnel_id, token).await?;
    }
    Ok(())
}

async fn create_tunnel(
    client: &reqwest::Client,
    account_id: &str,
    name: &str,
    token: &str,
) -> Result<String> {
    let url = format!("{CF_API_BASE}/accounts/{account_id}/cfd_tunnel");
    let body = serde_json::json!({ "name": name, "config_src": "cloudflare" });
    let tunnel: CfTunnel = cf_api_request(
        cf_req(client, reqwest::Method::POST, &url, token).json(&body),
        "create tunnel",
    )
    .await?;
    Ok(tunnel.id)
}

async fn configure_ingress(
    client: &reqwest::Client,
    account_id: &str,
    tunnel_id: &str,
    ssh_hostname: &str,
    token: &str,
) -> Result<()> {
    let url = format!("{CF_API_BASE}/accounts/{account_id}/cfd_tunnel/{tunnel_id}/configurations");
    let body = serde_json::json!({
        "config": {
            "ingress": [
                { "hostname": ssh_hostname, "service": "ssh://localhost:22" },
                { "service": "http_status:404" }
            ]
        }
    });
    let _: serde_json::Value = cf_api_request(
        cf_req(client, reqwest::Method::PUT, &url, token).json(&body),
        "configure tunnel ingress",
    )
    .await?;
    Ok(())
}

async fn get_tunnel_token(
    client: &reqwest::Client,
    account_id: &str,
    tunnel_id: &str,
    token: &str,
) -> Result<String> {
    let url = format!("{CF_API_BASE}/accounts/{account_id}/cfd_tunnel/{tunnel_id}/token");
    cf_api_request(
        cf_req(client, reqwest::Method::GET, &url, token),
        "fetch tunnel token",
    )
    .await
}

async fn ensure_no_dns_conflict(
    client: &reqwest::Client,
    zone_id: &str,
    name: &str,
    token: &str,
) -> Result<()> {
    let url = format!("{CF_API_BASE}/zones/{zone_id}/dns_records?name={name}");
    let records: Vec<CfDnsRecord> = cf_api_request(
        cf_req(client, reqwest::Method::GET, &url, token),
        "list DNS records",
    )
    .await?;
    if records.is_empty() {
        Ok(())
    } else {
        Err(IntegrationError::Validation(format!(
            "DNS record {name} already exists"
        )))
    }
}

async fn create_proxied_cname(
    client: &reqwest::Client,
    zone_id: &str,
    name: &str,
    content: &str,
    token: &str,
) -> Result<String> {
    let url = format!("{CF_API_BASE}/zones/{zone_id}/dns_records");
    let body = serde_json::json!({
        "type": "CNAME",
        "name": name,
        "content": content,
        "proxied": true,
    });
    let record: CfDnsRecord = cf_api_request(
        cf_req(client, reqwest::Method::POST, &url, token).json(&body),
        "create DNS record",
    )
    .await?;
    Ok(record.id)
}

async fn delete_tunnel(
    client: &reqwest::Client,
    account_id: &str,
    tunnel_id: &str,
    token: &str,
) -> Result<()> {
    let url = format!("{CF_API_BASE}/accounts/{account_id}/cfd_tunnel/{tunnel_id}?cascade=true");
    let _: serde_json::Value = cf_api_request(
        cf_req(client, reqwest::Method::DELETE, &url, token),
        "delete tunnel",
    )
    .await?;
    Ok(())
}

async fn delete_dns_record(
    client: &reqwest::Client,
    zone_id: &str,
    record_id: &str,
    token: &str,
) -> Result<()> {
    let url = format!("{CF_API_BASE}/zones/{zone_id}/dns_records/{record_id}");
    let _: serde_json::Value = cf_api_request(
        cf_req(client, reqwest::Method::DELETE, &url, token),
        "delete DNS record",
    )
    .await?;
    Ok(())
}

/// Builds a Cloudflare-safe tunnel name from a server name: `spin-<sanitized>`,
/// lowercased, non-alphanumerics dropped (spaces become hyphens), max 63 chars.
fn tunnel_name_for(server_name: &str) -> String {
    let sanitized: String = server_name
        .to_lowercase()
        .chars()
        .map(|c| if c == ' ' { '-' } else { c })
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    format!("spin-{sanitized}").chars().take(63).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunnel_name_sanitizes_and_prefixes() {
        assert_eq!(tunnel_name_for("My Server!"), "spin-my-server");
        assert_eq!(tunnel_name_for("prod-1"), "spin-prod-1");
    }

    #[test]
    fn tunnel_name_is_capped_at_63_chars() {
        let long = "a".repeat(100);
        assert_eq!(tunnel_name_for(&long).len(), 63);
    }
}
