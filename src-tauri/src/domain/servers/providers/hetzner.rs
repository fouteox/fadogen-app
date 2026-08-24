//! Hetzner Cloud provider implementation.

use serde::Deserialize;

use super::{ListPage, api_delete, api_get, api_post, fetch_all};
use crate::domain::integrations::model::IntegrationType;
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::servers::model::{
    CreateServerParams, ProviderServerInfo, ServerRegion, ServerSize, ServerSpecs, SshKeyRef,
};

const BASE_URL: &str = IntegrationType::HETZNER_API_BASE;

pub struct HetznerProvider;

// ---------------------------------------------------------------------------
// API response types
// ---------------------------------------------------------------------------

/// Hetzner paginates with `meta.pagination.next_page` (null on the last page).
#[derive(Deserialize, Default)]
struct HzMeta {
    #[serde(default)]
    pagination: HzPagination,
}

#[derive(Deserialize, Default)]
struct HzPagination {
    next_page: Option<u32>,
}

#[derive(Deserialize)]
struct LocationsResponse {
    locations: Vec<HzLocation>,
    #[serde(default)]
    meta: HzMeta,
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
    #[serde(default)]
    meta: HzMeta,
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
    #[serde(default)]
    meta: HzMeta,
}

impl ListPage<HzLocation> for LocationsResponse {
    fn into_items(self) -> Vec<HzLocation> {
        self.locations
    }
    fn next_url(&self, base: &str, query: &str) -> Option<String> {
        self.meta
            .pagination
            .next_page
            .map(|p| format!("{base}{query}&page={p}"))
    }
}

impl ListPage<HzServerType> for ServerTypesResponse {
    fn into_items(self) -> Vec<HzServerType> {
        self.server_types
    }
    fn next_url(&self, base: &str, query: &str) -> Option<String> {
        self.meta
            .pagination
            .next_page
            .map(|p| format!("{base}{query}&page={p}"))
    }
}

impl ListPage<HzImage> for ImagesResponse {
    fn into_items(self) -> Vec<HzImage> {
        self.images
    }
    fn next_url(&self, base: &str, query: &str) -> Option<String> {
        self.meta
            .pagination
            .next_page
            .map(|p| format!("{base}{query}&page={p}"))
    }
}

#[derive(Deserialize)]
struct HzImage {
    name: Option<String>,
    os_flavor: String,
    architecture: String,
}

#[derive(Deserialize)]
struct SshKeyResponse {
    ssh_key: HzSshKey,
}

#[derive(Deserialize)]
struct HzSshKey {
    id: u64,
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
        let locations: Vec<HzLocation> = fetch_all::<HzLocation, LocationsResponse>(
            token,
            &format!("{BASE_URL}/locations"),
            "?per_page=50",
            "Hetzner list locations",
        )
        .await?;

        Ok(locations
            .into_iter()
            .map(|l| ServerRegion {
                slug: l.name,
                display_name: format!("{}, {}", l.city, l.country),
            })
            .collect())
    }

    pub async fn list_sizes(&self, token: &str) -> Result<Vec<ServerSize>> {
        let server_types: Vec<HzServerType> = fetch_all::<HzServerType, ServerTypesResponse>(
            token,
            &format!("{BASE_URL}/server_types"),
            "?per_page=50",
            "Hetzner list server types",
        )
        .await?;

        Ok(server_types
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

    pub async fn get_latest_debian_image(&self, token: &str, size_slug: &str) -> Result<String> {
        // A server type is either x86 or arm; pairing an x86 image with an arm
        // server type (or vice-versa) makes Hetzner reject creation with HTTP
        // 412. Resolve the chosen type's architecture and pick a Debian image
        // for it. The image name (e.g. "debian-12") then resolves to that arch.
        let types: Vec<HzServerType> = fetch_all::<HzServerType, ServerTypesResponse>(
            token,
            &format!("{BASE_URL}/server_types"),
            "?per_page=50",
            "Hetzner list server types",
        )
        .await?;
        let architecture = types
            .iter()
            .find(|t| t.name == size_slug)
            .map(|t| t.architecture.as_str())
            .ok_or_else(|| {
                ServerError::CloudProvider(format!("Unknown Hetzner server type '{size_slug}'"))
            })?;

        let images: Vec<HzImage> = fetch_all::<HzImage, ImagesResponse>(
            token,
            &format!("{BASE_URL}/images"),
            &format!("?type=system&sort=created:desc&architecture={architecture}&per_page=50"),
            "Hetzner list images",
        )
        .await?;

        select_debian_image(images, architecture).ok_or_else(|| {
            ServerError::CloudProvider(format!(
                "No Debian {}+ image found on Hetzner for architecture {architecture}",
                super::MIN_DEBIAN_MAJOR
            ))
        })
    }

    pub async fn register_ssh_key(
        &self,
        token: &str,
        name: &str,
        public_key: &str,
    ) -> Result<SshKeyRef> {
        let body = serde_json::json!({ "name": name, "public_key": public_key });
        let resp: SshKeyResponse = api_post(
            token,
            format!("{BASE_URL}/ssh_keys"),
            &body,
            "Hetzner register SSH key",
        )
        .await?;

        let id = resp.ssh_key.id.to_string();
        Ok(SshKeyRef {
            create_value: id.clone(),
            registered_id: Some(id),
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
        if let Some(key_ref) = &params.ssh_key_ref {
            // Hetzner's `ssh_keys` accepts a numeric id or a string name; send a
            // registered id as a JSON number.
            let value = key_ref
                .parse::<u64>()
                .map(serde_json::Value::from)
                .unwrap_or_else(|_| serde_json::Value::from(key_ref.as_str()));
            body["ssh_keys"] = serde_json::json!([value]);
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

    pub async fn get_server_ip(&self, token: &str, provider_id: &str) -> Result<Option<String>> {
        let resp: CreateServerResponse = api_get(
            token,
            format!("{BASE_URL}/servers/{provider_id}"),
            "Hetzner get server",
        )
        .await?;

        Ok(server_to_info(&resp.server).public_ipv4)
    }

    pub async fn delete_server(&self, token: &str, provider_id: &str) -> Result<()> {
        api_delete(
            token,
            format!("{BASE_URL}/servers/{provider_id}"),
            "Hetzner delete server",
        )
        .await
    }

    pub async fn delete_ssh_key(&self, token: &str, key_id: &str) -> Result<()> {
        api_delete(
            token,
            format!("{BASE_URL}/ssh_keys/{key_id}"),
            "Hetzner delete SSH key",
        )
        .await
    }
}

/// Picks the newest supported Debian image name for `architecture` by major
/// version parsed from the name (e.g. `debian-13`), never by the API's list
/// order. Hetzner lists newest-first, so on equal majors the first (most
/// recent) image wins.
fn select_debian_image(images: Vec<HzImage>, architecture: &str) -> Option<String> {
    super::pick_newest_debian(images.into_iter().filter_map(|i| {
        if i.os_flavor != "debian" || i.architecture != architecture {
            return None;
        }
        let name = i.name?;
        let major = super::debian_major(&name)?;
        Some((major, name))
    }))
}

fn server_to_info(s: &HzServer) -> ProviderServerInfo {
    ProviderServerInfo {
        provider_id: s.id.to_string(),
        public_ipv4: s.public_net.ipv4.as_ref().map(|ip| ip.ip.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(name: Option<&str>, os_flavor: &str, architecture: &str) -> HzImage {
        HzImage {
            name: name.map(str::to_string),
            os_flavor: os_flavor.to_string(),
            architecture: architecture.to_string(),
        }
    }

    #[test]
    fn select_debian_image_picks_the_newest_major_for_the_architecture() {
        // Shuffled majors + a matching-major image of the wrong architecture:
        // the newest x86 Debian wins.
        let images = vec![
            image(Some("debian-12"), "debian", "x86"),
            image(Some("debian-13"), "debian", "arm"),
            image(Some("debian-13"), "debian", "x86"),
            image(Some("ubuntu-24.04"), "ubuntu", "x86"),
        ];
        assert_eq!(
            select_debian_image(images, "x86").as_deref(),
            Some("debian-13")
        );
    }

    #[test]
    fn select_debian_image_keeps_the_first_image_on_equal_majors() {
        // The API lists newest-first (sort=created:desc): with two Debian 13
        // snapshots, the first — the most recent — must win.
        let images = vec![
            image(Some("debian-13"), "debian", "arm"),
            image(Some("debian-13-old"), "debian", "arm"),
        ];
        assert_eq!(
            select_debian_image(images, "arm").as_deref(),
            Some("debian-13")
        );
    }

    #[test]
    fn select_debian_image_refuses_anything_below_debian_13() {
        let images = vec![
            image(Some("debian-12"), "debian", "x86"),
            image(None, "debian", "x86"),
        ];
        assert_eq!(select_debian_image(images, "x86"), None);
    }
}
