//! Hetzner Cloud provider implementation.

use serde::Deserialize;

use super::{api_delete, api_get, api_post};
use crate::domain::integrations::error::{IntegrationError, Result};
use crate::domain::integrations::model::IntegrationType;
use crate::domain::servers::model::{
    CreateServerParams, ProviderServerInfo, ServerRegion, ServerSize, ServerSpecs,
};

const BASE_URL: &str = IntegrationType::HETZNER_API_BASE;

pub struct HetznerProvider;

// ---------------------------------------------------------------------------
// API response types
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct LocationsResponse {
    locations: Vec<HzLocation>,
}

#[derive(Deserialize)]
struct HzLocation {
    name: String,
    city: String,
    country: String,
}

#[derive(Deserialize)]
struct ServerTypesResponse {
    server_types: Vec<HzServerType>,
}

#[derive(Deserialize)]
struct HzServerType {
    name: String,
    description: String,
    cores: u32,
    memory: f64,
    disk: u64,
    prices: Vec<HzPrice>,
    architecture: String,
}

#[derive(Deserialize)]
struct HzPrice {
    location: String,
    price_monthly: HzPriceValue,
}

#[derive(Deserialize)]
struct HzPriceValue {
    gross: String,
}

#[derive(Deserialize)]
struct ImagesResponse {
    images: Vec<HzImage>,
}

#[derive(Deserialize)]
struct HzImage {
    id: u64,
    name: Option<String>,
    os_flavor: String,
    architecture: String,
}

#[derive(Deserialize)]
struct CreateServerResponse {
    server: HzServer,
}

#[derive(Deserialize)]
struct HzServer {
    id: u64,
    public_net: HzPublicNet,
}

#[derive(Deserialize)]
struct HzPublicNet {
    ipv4: Option<HzIp>,
}

#[derive(Deserialize)]
struct HzIp {
    ip: String,
}

// ---------------------------------------------------------------------------
// Implementation
// ---------------------------------------------------------------------------

impl HetznerProvider {
    pub async fn list_regions(&self, token: &str) -> Result<Vec<ServerRegion>> {
        let resp: LocationsResponse = api_get(
            token,
            format!("{BASE_URL}/locations"),
            "Hetzner list locations",
        )
        .await?;

        Ok(resp
            .locations
            .into_iter()
            .map(|l| ServerRegion {
                slug: l.name,
                display_name: format!("{}, {}", l.city, l.country),
            })
            .collect())
    }

    pub async fn list_sizes(&self, token: &str) -> Result<Vec<ServerSize>> {
        let resp: ServerTypesResponse = api_get(
            token,
            format!("{BASE_URL}/server_types"),
            "Hetzner list server types",
        )
        .await?;

        Ok(resp
            .server_types
            .into_iter()
            .map(|st| {
                let price = st
                    .prices
                    .first()
                    .and_then(|p| p.price_monthly.gross.parse::<f64>().ok())
                    .unwrap_or(0.0);
                let available_regions: Vec<String> =
                    st.prices.iter().map(|p| p.location.clone()).collect();

                let display = format!("{} ({})", st.description, st.architecture);

                ServerSize {
                    slug: st.name,
                    display_name: display,
                    specs: ServerSpecs {
                        vcpus: st.cores,
                        memory_mb: (st.memory * 1024.0) as u64,
                        disk_gb: st.disk,
                    },
                    price_monthly: price,
                    available_regions,
                }
            })
            .collect())
    }

    pub async fn get_latest_debian_image(&self, token: &str) -> Result<String> {
        let resp: ImagesResponse = api_get(
            token,
            format!("{BASE_URL}/images?type=system&sort=created:desc&architecture=x86"),
            "Hetzner list images",
        )
        .await?;

        resp.images
            .into_iter()
            .find(|i| i.os_flavor == "debian" && i.architecture == "x86")
            .map(|i| i.name.unwrap_or_else(|| i.id.to_string()))
            .ok_or_else(|| {
                IntegrationError::CloudProvider("No Debian image found on Hetzner".into())
            })
    }

    pub async fn create_server(&self, params: CreateServerParams) -> Result<ProviderServerInfo> {
        let mut body = serde_json::json!({
            "name": params.name,
            "location": params.region_slug,
            "server_type": params.size_slug,
            "image": params.image,
            "start_after_create": true,
        });
        if let Some(key_id) = &params.ssh_key_id {
            body["ssh_keys"] = serde_json::json!([key_id]);
        }

        let resp: CreateServerResponse = api_post(
            &params.token,
            format!("{BASE_URL}/servers"),
            &body,
            "Hetzner create server",
        )
        .await?;

        Ok(server_to_info(&resp.server))
    }

    pub async fn delete_server(&self, token: &str, provider_id: &str) -> Result<()> {
        api_delete(
            token,
            format!("{BASE_URL}/servers/{provider_id}"),
            "Hetzner delete server",
        )
        .await
    }
}

fn server_to_info(s: &HzServer) -> ProviderServerInfo {
    ProviderServerInfo {
        provider_id: s.id.to_string(),
        public_ipv4: s.public_net.ipv4.as_ref().map(|ip| ip.ip.clone()),
    }
}
