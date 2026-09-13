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
use crate::infra::http::{reqwest, send_validated};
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
    let resp = send_validated(request, &format!("Cloudflare {context}"))
        .await
        .map_err(|e| IntegrationError::Validation(e.to_string()))?;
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

/// A connector client in the `cfd_tunnel/{id}/connections` response. The live edge
/// connections are nested under each client's `conns`; a top-level (per-client)
/// shape would silently never match, so the nesting is parsed explicitly.
#[derive(Deserialize)]
struct CfTunnelClient {
    #[serde(default)]
    conns: Vec<CfTunnelConn>,
}

#[derive(Deserialize)]
struct CfTunnelConn {
    /// A connection still trying to reconnect has no live edge connection, so it
    /// doesn't count as the connector being online. Cloudflare returns this field
    /// in snake_case (matched by the default serde naming).
    #[serde(default)]
    is_pending_reconnect: Option<bool>,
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
/// pointing at it, returning the ids/token to persist. Creates the tunnel,
/// points its ingress at the host sshd (see [`SSH_INGRESS_SERVICE`]), fetches
/// the connector token, then creates the DNS record — rolling the tunnel back
/// if any step after creation fails, so a retry starts clean.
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

/// The id + connector token of a freshly created replacement tunnel, to persist
/// on the server during a tunnel-token rotation.
pub struct ReplacementTunnel {
    pub tunnel_id: String,
    pub tunnel_token: String,
}

/// Creates (or reuses) a **replacement** tunnel for a credential rotation: a fresh
/// tunnel pointing its ingress at the same host sshd, with a brand-new
/// connector token, leaving the server's existing tunnel untouched (the rotation
/// cuts over to this one only after verifying it). The name is stamped with the
/// rotation `generation` and **found-or-created**, so a retried rotation reuses the
/// same tunnel instead of leaking a duplicate. Rolls the new tunnel back if
/// configuring its ingress or fetching its token fails.
pub async fn create_replacement_tunnel(
    creds: &IntegrationCredentials,
    server_name: &str,
    generation: u64,
    ssh_hostname: &str,
) -> Result<ReplacementTunnel> {
    let token = creds.as_bearer_token()?;
    let client = api_client()?;
    let account_id = first_account_id(&client, token).await?;

    let name = tunnel_name_for_rotation(server_name, generation);
    let (tunnel_id, freshly_created) =
        match find_tunnel_by_name(&client, &account_id, &name, token).await? {
            Some(id) => (id, false),
            None => (
                create_tunnel(&client, &account_id, &name, token).await?,
                true,
            ),
        };

    let result = async {
        configure_ingress(&client, &account_id, &tunnel_id, ssh_hostname, token).await?;
        let tunnel_token = get_tunnel_token(&client, &account_id, &tunnel_id, token).await?;
        Ok(ReplacementTunnel {
            tunnel_id: tunnel_id.clone(),
            tunnel_token,
        })
    }
    .await;

    // Only roll back a tunnel this call created — never one reused from a prior
    // attempt (it may already carry a live connector).
    if result.is_err() && freshly_created {
        let _ = delete_tunnel(&client, &account_id, &tunnel_id, token).await;
    }
    result
}

/// Repoints the tunnel SSH hostname's DNS CNAME at `new_tunnel_id` in place (same
/// record id, same hostname), so `ssh.<zone>` resolves to the new tunnel. An
/// idempotent `PATCH` — the security-critical cutover of a tunnel rotation, with
/// no NXDOMAIN window that a delete+recreate would open.
pub async fn repoint_tunnel_dns(
    creds: &IntegrationCredentials,
    zone_id: &str,
    dns_record_id: &str,
    ssh_subdomain: &str,
    new_tunnel_id: &str,
) -> Result<()> {
    let token = creds.as_bearer_token()?;
    let client = api_client()?;
    let cname_target = format!("{new_tunnel_id}.cfargotunnel.com");
    update_proxied_cname(
        &client,
        zone_id,
        dns_record_id,
        ssh_subdomain,
        &cname_target,
        token,
    )
    .await
}

/// Whether `tunnel_id` currently has at least one live connector connection at the
/// edge — the out-of-band proof a freshly swapped connector has registered, used
/// to gate the DNS cutover (never point the hostname at an empty tunnel).
pub async fn tunnel_has_active_connection(
    creds: &IntegrationCredentials,
    tunnel_id: &str,
) -> Result<bool> {
    let token = creds.as_bearer_token()?;
    let client = api_client()?;
    let account_id = first_account_id(&client, token).await?;
    let url = format!("{CF_API_BASE}/accounts/{account_id}/cfd_tunnel/{tunnel_id}/connections");
    let clients: Vec<CfTunnelClient> = cf_api_request(
        cf_req(&client, reqwest::Method::GET, &url, token),
        "list tunnel connections",
    )
    .await?;
    // Live iff some connector has at least one edge connection that is NOT a
    // disconnected `pending_reconnect` ghost (Cloudflare keeps those for minutes
    // after a connector leaves, so a non-empty list alone doesn't prove liveness).
    Ok(clients
        .iter()
        .flat_map(|c| &c.conns)
        .any(|conn| conn.is_pending_reconnect != Some(true)))
}

/// Deletes a tunnel by id (cascade), tolerating a 404 — used to invalidate the old
/// connector token after a verified rotation cutover, and idempotent on resume.
pub async fn delete_tunnel_by_id(creds: &IntegrationCredentials, tunnel_id: &str) -> Result<()> {
    let token = creds.as_bearer_token()?;
    let client = api_client()?;
    let account_id = first_account_id(&client, token).await?;
    delete_tunnel(&client, &account_id, tunnel_id, token).await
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

/// Ingress service the tunnel's SSH hostname routes to. The connector runs as a
/// rootless container Unit on the server (ADR 0005), where `localhost` is the
/// container itself — `host.containers.internal` reaches the host's sshd through
/// pasta (the default since Podman 5.3, with sshd listening on all interfaces,
/// as Debian ships it). Proven end to end by spike #15.
const SSH_INGRESS_SERVICE: &str = "ssh://host.containers.internal:22";

/// Builds the tunnel ingress configuration: the SSH hostname routed to the host
/// sshd, closed by the mandatory catch-all 404 rule.
fn ssh_ingress_config(ssh_hostname: &str) -> serde_json::Value {
    serde_json::json!({
        "config": {
            "ingress": [
                { "hostname": ssh_hostname, "service": SSH_INGRESS_SERVICE },
                { "service": "http_status:404" }
            ]
        }
    })
}

async fn configure_ingress(
    client: &reqwest::Client,
    account_id: &str,
    tunnel_id: &str,
    ssh_hostname: &str,
    token: &str,
) -> Result<()> {
    let url = format!("{CF_API_BASE}/accounts/{account_id}/cfd_tunnel/{tunnel_id}/configurations");
    let _: serde_json::Value = cf_api_request(
        cf_req(client, reqwest::Method::PUT, &url, token).json(&ssh_ingress_config(ssh_hostname)),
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

/// Returns the id of a non-deleted tunnel with exactly this name, if one exists —
/// lets a retried rotation reuse the (generation-stamped) tunnel it already
/// created instead of minting a duplicate.
async fn find_tunnel_by_name(
    client: &reqwest::Client,
    account_id: &str,
    name: &str,
    token: &str,
) -> Result<Option<String>> {
    let url = format!(
        "{CF_API_BASE}/accounts/{account_id}/cfd_tunnel?name={name}&is_deleted=false&per_page=1"
    );
    let tunnels: Vec<CfTunnel> = cf_api_request(
        cf_req(client, reqwest::Method::GET, &url, token),
        "find tunnel by name",
    )
    .await?;
    Ok(tunnels.into_iter().next().map(|t| t.id))
}

/// Updates an existing proxied CNAME record's content in place (same record id and
/// name), keeping it proxied. Used to repoint the tunnel hostname at a new tunnel.
async fn update_proxied_cname(
    client: &reqwest::Client,
    zone_id: &str,
    record_id: &str,
    name: &str,
    content: &str,
    token: &str,
) -> Result<()> {
    let url = format!("{CF_API_BASE}/zones/{zone_id}/dns_records/{record_id}");
    let body = serde_json::json!({
        "type": "CNAME",
        "name": name,
        "content": content,
        "proxied": true,
    });
    let _: CfDnsRecord = cf_api_request(
        cf_req(client, reqwest::Method::PATCH, &url, token).json(&body),
        "update DNS record",
    )
    .await?;
    Ok(())
}

async fn delete_tunnel(
    client: &reqwest::Client,
    account_id: &str,
    tunnel_id: &str,
    token: &str,
) -> Result<()> {
    let url = format!("{CF_API_BASE}/accounts/{account_id}/cfd_tunnel/{tunnel_id}?cascade=true");
    let resp = cf_req(client, reqwest::Method::DELETE, &url, token)
        .send()
        .await
        .map_err(|e| IntegrationError::Validation(format!("Cloudflare delete tunnel: {e}")))?;
    // 404 = the tunnel is already gone → treat as success so a teardown is
    // idempotent: `dematerialize_tunnel` re-run after a successful teardown but a
    // failed local blob write must not error on an already-deleted tunnel.
    if resp.status().is_success() || resp.status().as_u16() == 404 {
        Ok(())
    } else {
        Err(IntegrationError::Validation(format!(
            "Cloudflare delete tunnel: HTTP {}",
            resp.status()
        )))
    }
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

/// Lowercases a server name into a Cloudflare-safe label fragment: spaces become
/// hyphens, non-alphanumerics are dropped.
fn sanitize_name(server_name: &str) -> String {
    server_name
        .to_lowercase()
        .chars()
        .map(|c| if c == ' ' { '-' } else { c })
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect()
}

/// Builds a Cloudflare-safe tunnel name from a server name: `fadogen-<sanitized>`,
/// lowercased, non-alphanumerics dropped (spaces become hyphens), max 63 chars.
fn tunnel_name_for(server_name: &str) -> String {
    format!("fadogen-{}", sanitize_name(server_name))
        .chars()
        .take(63)
        .collect()
}

/// Builds the **replacement** tunnel name for a rotation: `fadogen-<sanitized>-g<gen>`,
/// max 63 chars. Stamping the generation makes the name deterministic per rotation,
/// so find-or-create reuses the same tunnel across retries (no duplicates); the
/// `-g<gen>` suffix is always preserved (the sanitized prefix is truncated first).
fn tunnel_name_for_rotation(server_name: &str, generation: u64) -> String {
    let suffix = format!("-g{generation}");
    let prefix = format!("fadogen-{}", sanitize_name(server_name));
    let max_prefix = 63usize.saturating_sub(suffix.len());
    let prefix: String = prefix.chars().take(max_prefix).collect();
    format!("{prefix}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ingress_targets_the_host_sshd_through_the_container_boundary() {
        // The connector runs as a rootless container Unit on the server, where
        // `localhost` is the container itself — the ingress must aim at the host
        // sshd via `host.containers.internal` (pasta's host alias, spike #15).
        let config = ssh_ingress_config("ssh.example.com");
        let rules = config["config"]["ingress"].as_array().unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0]["hostname"], "ssh.example.com");
        assert_eq!(rules[0]["service"], "ssh://host.containers.internal:22");
        // The catch-all 404 must close the ingress list.
        assert_eq!(rules[1]["service"], "http_status:404");
        assert!(rules[1].get("hostname").is_none());
    }

    #[test]
    fn tunnel_name_sanitizes_and_prefixes() {
        assert_eq!(tunnel_name_for("My Server!"), "fadogen-my-server");
        assert_eq!(tunnel_name_for("prod-1"), "fadogen-prod-1");
    }

    #[test]
    fn tunnel_name_is_capped_at_63_chars() {
        let long = "a".repeat(100);
        assert_eq!(tunnel_name_for(&long).len(), 63);
    }

    #[test]
    fn rotation_tunnel_name_stamps_the_generation() {
        assert_eq!(
            tunnel_name_for_rotation("My Server!", 3),
            "fadogen-my-server-g3"
        );
        // A different generation yields a distinct name, so find-or-create never
        // confuses one rotation's tunnel with another's.
        assert_ne!(
            tunnel_name_for_rotation("My Server!", 3),
            tunnel_name_for_rotation("My Server!", 4)
        );
    }

    #[test]
    fn rotation_tunnel_name_keeps_the_generation_suffix_when_capped() {
        let long = "a".repeat(100);
        let name = tunnel_name_for_rotation(&long, 12);
        assert!(name.len() <= 63, "must respect the 63-char limit");
        assert!(
            name.ends_with("-g12"),
            "the generation suffix is preserved even when the prefix is truncated"
        );
    }

    /// Liveness is read from the NESTED per-connector `conns[]` (snake_case
    /// `is_pending_reconnect`); a tunnel whose only connections are disconnected
    /// `pending_reconnect` ghosts is NOT live — the gate that stops a DNS repoint
    /// onto a connector-less tunnel. (A top-level/camelCase shape would silently
    /// decode every connection to `None` and treat any non-empty list as live.)
    fn live(json: &str) -> bool {
        let clients: Vec<CfTunnelClient> = serde_json::from_str(json).unwrap();
        clients
            .iter()
            .flat_map(|c| &c.conns)
            .any(|conn| conn.is_pending_reconnect != Some(true))
    }

    #[test]
    fn tunnel_connection_liveness_ignores_pending_reconnect_ghosts() {
        // A live connection alongside a ghost → live.
        assert!(live(
            r#"[{"id":"c1","conns":[{"id":"x","is_pending_reconnect":false},{"id":"y","is_pending_reconnect":true}]}]"#
        ));
        // Only ghost connections → NOT live (the bug the gate guards against).
        assert!(!live(
            r#"[{"id":"c1","conns":[{"id":"y","is_pending_reconnect":true}]}]"#
        ));
        // No connectors at all → not live.
        assert!(!live("[]"));
        // A connector with an empty conns list → not live.
        assert!(!live(r#"[{"id":"c1","conns":[]}]"#));
        // The field absent defaults to None (treated as live).
        assert!(live(r#"[{"id":"c1","conns":[{"id":"z"}]}]"#));
    }
}
