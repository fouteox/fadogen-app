//! Linode (Akamai) cloud provider implementation.

use serde::Deserialize;

use super::{api_delete, api_get, api_post};
use crate::domain::integrations::error::{IntegrationError, Result};
use crate::domain::integrations::model::IntegrationType;
use crate::domain::servers::model::{
    CreateServerParams, ProviderServerInfo, ServerRegion, ServerSize, ServerSpecs, SshKeyRef,
};

const BASE_URL: &str = IntegrationType::LINODE_API_BASE;

pub struct LinodeProvider;

// ---------------------------------------------------------------------------
// API response types
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct PaginatedResponse<T> {
    data: Vec<T>,
}

#[derive(Deserialize)]
struct LnRegion {
    id: String,
    label: String,
    country: String,
}

#[derive(Deserialize)]
struct LnType {
    id: String,
    label: String,
    vcpus: u32,
    memory: u64,
    disk: u64,
    price: LnPrice,
    #[serde(default)]
    region_prices: Vec<LnRegionPrice>,
}

#[derive(Deserialize)]
struct LnPrice {
    monthly: Option<f64>,
}

#[derive(Deserialize)]
struct LnRegionPrice {
    id: String,
}

#[derive(Deserialize)]
struct LnImage {
    id: String,
    vendor: Option<String>,
}

#[derive(Deserialize)]
struct LnInstance {
    id: u64,
    ipv4: Vec<String>,
}

// ---------------------------------------------------------------------------
// Implementation
// ---------------------------------------------------------------------------

impl LinodeProvider {
    pub async fn list_regions(&self, token: &str) -> Result<Vec<ServerRegion>> {
        let resp: PaginatedResponse<LnRegion> =
            api_get(token, format!("{BASE_URL}/regions"), "Linode list regions").await?;

        Ok(resp
            .data
            .into_iter()
            .map(|r| ServerRegion {
                slug: r.id,
                display_name: format!("{} ({})", r.label, r.country),
            })
            .collect())
    }

    pub async fn list_sizes(&self, token: &str) -> Result<Vec<ServerSize>> {
        let resp: PaginatedResponse<LnType> = api_get(
            token,
            format!("{BASE_URL}/linode/types"),
            "Linode list types",
        )
        .await?;

        Ok(resp
            .data
            .into_iter()
            .map(|t| {
                let available_regions: Vec<String> =
                    t.region_prices.iter().map(|rp| rp.id.clone()).collect();

                ServerSize {
                    slug: t.id,
                    display_name: t.label,
                    specs: ServerSpecs {
                        vcpus: t.vcpus,
                        memory_mb: t.memory,
                        disk_gb: t.disk / 1024,
                    },
                    price_monthly: t.price.monthly.unwrap_or(0.0),
                    available_regions,
                }
            })
            .collect())
    }

    pub async fn get_latest_debian_image(&self, token: &str) -> Result<String> {
        let resp: PaginatedResponse<LnImage> =
            api_get(token, format!("{BASE_URL}/images"), "Linode list images").await?;

        resp.data
            .into_iter()
            .rfind(|i| {
                i.vendor
                    .as_deref()
                    .is_some_and(|v| v.to_lowercase() == "debian")
            })
            .map(|i| i.id)
            .ok_or_else(|| {
                IntegrationError::CloudProvider("No Debian image found on Linode".into())
            })
    }

    /// Linode authorizes raw public keys at instance creation (`authorized_keys`),
    /// so no registration call is needed — the key is inlined directly.
    pub async fn register_ssh_key(
        &self,
        _token: &str,
        _name: &str,
        public_key: &str,
    ) -> Result<SshKeyRef> {
        Ok(SshKeyRef {
            create_value: public_key.to_string(),
            registered_id: None,
        })
    }

    pub async fn create_server(&self, params: CreateServerParams) -> Result<ProviderServerInfo> {
        let mut body = serde_json::json!({
            "label": params.name,
            "region": params.region_slug,
            "type": params.size_slug,
            "image": params.image,
            "root_pass": uuid::Uuid::new_v4().to_string(),
        });
        if let Some(public_key) = &params.ssh_key_ref {
            body["authorized_keys"] = serde_json::json!([public_key]);
        }

        let resp: LnInstance = api_post(
            &params.token,
            format!("{BASE_URL}/linode/instances"),
            &body,
            "Linode create instance",
        )
        .await?;

        Ok(instance_to_info(&resp))
    }

    pub async fn get_server_ip(&self, token: &str, provider_id: &str) -> Result<Option<String>> {
        let resp: LnInstance = api_get(
            token,
            format!("{BASE_URL}/linode/instances/{provider_id}"),
            "Linode get instance",
        )
        .await?;

        Ok(instance_to_info(&resp).public_ipv4)
    }

    pub async fn delete_server(&self, token: &str, provider_id: &str) -> Result<()> {
        api_delete(
            token,
            format!("{BASE_URL}/linode/instances/{provider_id}"),
            "Linode delete instance",
        )
        .await
    }

    /// Removes a key from the Linode profile. Unused by the create flow (which
    /// inlines raw keys) but kept to satisfy the provider interface.
    pub async fn delete_ssh_key(&self, token: &str, key_id: &str) -> Result<()> {
        api_delete(
            token,
            format!("{BASE_URL}/profile/sshkeys/{key_id}"),
            "Linode delete SSH key",
        )
        .await
    }
}

fn instance_to_info(i: &LnInstance) -> ProviderServerInfo {
    ProviderServerInfo {
        provider_id: i.id.to_string(),
        public_ipv4: i.ipv4.first().cloned(),
    }
}
