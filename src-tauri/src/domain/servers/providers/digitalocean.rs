//! DigitalOcean cloud provider implementation.

use serde::Deserialize;

use super::{ListPage, api_delete, api_get, api_post, fetch_all};
use crate::domain::integrations::model::IntegrationType;
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::servers::model::{
    CreateServerParams, ProviderServerInfo, ServerRegion, ServerSize, ServerSpecs, SshKeyRef,
};

const BASE_URL: &str = IntegrationType::DIGITALOCEAN_API_BASE;

pub struct DigitalOceanProvider;

// ---------------------------------------------------------------------------
// API response types
// ---------------------------------------------------------------------------

/// DigitalOcean returns the next page's full URL under `links.pages.next`.
#[derive(Deserialize, Default)]
struct DoLinks {
    #[serde(default)]
    pages: DoPages,
}

#[derive(Deserialize, Default)]
struct DoPages {
    next: Option<String>,
}

#[derive(Deserialize)]
struct RegionsResponse {
    regions: Vec<DoRegion>,
    #[serde(default)]
    links: DoLinks,
}

#[derive(Deserialize)]
struct DoRegion {
    slug: String,
    name: String,
    available: bool,
}

#[derive(Deserialize)]
struct SizesResponse {
    sizes: Vec<DoSize>,
    #[serde(default)]
    links: DoLinks,
}

#[derive(Deserialize)]
struct DoSize {
    slug: String,
    vcpus: u32,
    memory: u64,
    disk: u64,
    price_monthly: f64,
    available: bool,
    regions: Vec<String>,
}

#[derive(Deserialize)]
struct ImagesResponse {
    images: Vec<DoImage>,
    #[serde(default)]
    links: DoLinks,
}

#[derive(Deserialize)]
struct DoImage {
    slug: Option<String>,
    distribution: String,
}

impl ListPage<DoRegion> for RegionsResponse {
    fn into_items(self) -> Vec<DoRegion> {
        self.regions
    }
    fn next_url(&self, _base: &str, _query: &str) -> Option<String> {
        self.links.pages.next.clone()
    }
}

impl ListPage<DoSize> for SizesResponse {
    fn into_items(self) -> Vec<DoSize> {
        self.sizes
    }
    fn next_url(&self, _base: &str, _query: &str) -> Option<String> {
        self.links.pages.next.clone()
    }
}

impl ListPage<DoImage> for ImagesResponse {
    fn into_items(self) -> Vec<DoImage> {
        self.images
    }
    fn next_url(&self, _base: &str, _query: &str) -> Option<String> {
        self.links.pages.next.clone()
    }
}

#[derive(Deserialize)]
struct SshKeyResponse {
    ssh_key: DoSshKey,
}

#[derive(Deserialize)]
struct DoSshKey {
    id: u64,
}

#[derive(Deserialize)]
struct CreateDropletResponse {
    droplet: DoDroplet,
}

#[derive(Deserialize)]
struct DoDroplet {
    id: u64,
    networks: DoNetworks,
}

#[derive(Deserialize)]
struct DoNetworks {
    v4: Vec<DoNetwork>,
}

#[derive(Deserialize)]
struct DoNetwork {
    ip_address: String,
    #[serde(rename = "type")]
    network_type: String,
}

// ---------------------------------------------------------------------------
// Implementation
// ---------------------------------------------------------------------------

impl DigitalOceanProvider {
    pub async fn list_regions(&self, token: &str) -> Result<Vec<ServerRegion>> {
        let regions: Vec<DoRegion> = fetch_all::<DoRegion, RegionsResponse>(
            token,
            &format!("{BASE_URL}/regions"),
            "?per_page=200",
            "DigitalOcean list regions",
        )
        .await?;

        Ok(regions
            .into_iter()
            .filter(|r| r.available)
            .map(|r| ServerRegion {
                slug: r.slug,
                display_name: r.name,
            })
            .collect())
    }

    pub async fn list_sizes(&self, token: &str) -> Result<Vec<ServerSize>> {
        let sizes: Vec<DoSize> = fetch_all::<DoSize, SizesResponse>(
            token,
            &format!("{BASE_URL}/sizes"),
            "?per_page=200",
            "DigitalOcean list sizes",
        )
        .await?;

        Ok(sizes
            .into_iter()
            .filter(|s| s.available)
            .map(|s| ServerSize {
                slug: s.slug.clone(),
                display_name: s.slug,
                specs: ServerSpecs {
                    vcpus: s.vcpus,
                    memory_mb: s.memory,
                    disk_gb: s.disk,
                },
                price_monthly: s.price_monthly,
                available_regions: s.regions,
            })
            .collect())
    }

    pub async fn get_latest_debian_image(&self, token: &str, _size_slug: &str) -> Result<String> {
        let images: Vec<DoImage> = fetch_all::<DoImage, ImagesResponse>(
            token,
            &format!("{BASE_URL}/images"),
            "?type=distribution&per_page=200",
            "DigitalOcean list images",
        )
        .await?;

        select_debian_image(images).ok_or_else(|| {
            ServerError::CloudProvider(format!(
                "No Debian {}+ image found on DigitalOcean",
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
            format!("{BASE_URL}/account/keys"),
            &body,
            "DigitalOcean register SSH key",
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
            "region": params.region_slug,
            "size": params.size_slug,
            "image": params.image,
        });
        if let Some(key_ref) = &params.ssh_key_ref {
            body["ssh_keys"] = serde_json::json!([ssh_key_value(key_ref)]);
        }

        let resp: CreateDropletResponse = api_post(
            &params.token,
            format!("{BASE_URL}/droplets"),
            &body,
            "DigitalOcean create server",
        )
        .await?;

        Ok(droplet_to_info(&resp.droplet))
    }

    pub async fn get_server_ip(&self, token: &str, provider_id: &str) -> Result<Option<String>> {
        let resp: CreateDropletResponse = api_get(
            token,
            format!("{BASE_URL}/droplets/{provider_id}"),
            "DigitalOcean get server",
        )
        .await?;

        Ok(droplet_to_info(&resp.droplet).public_ipv4)
    }

    pub async fn delete_server(&self, token: &str, provider_id: &str) -> Result<()> {
        api_delete(
            token,
            format!("{BASE_URL}/droplets/{provider_id}"),
            "DigitalOcean delete server",
        )
        .await
    }

    pub async fn delete_ssh_key(&self, token: &str, key_id: &str) -> Result<()> {
        api_delete(
            token,
            format!("{BASE_URL}/account/keys/{key_id}"),
            "DigitalOcean delete SSH key",
        )
        .await
    }
}

/// Picks the newest supported Debian image slug by major version parsed from
/// the slug (e.g. `debian-13-x64`), never by the API's list order.
fn select_debian_image(images: Vec<DoImage>) -> Option<String> {
    super::pick_newest_debian(images.into_iter().filter_map(|i| {
        if !i.distribution.eq_ignore_ascii_case("debian") {
            return None;
        }
        let slug = i.slug?;
        let major = super::debian_major(&slug)?;
        Some((major, slug))
    }))
}

/// DigitalOcean's `ssh_keys` field accepts a numeric key id or a string
/// fingerprint; send a registered id as a JSON number, anything else as a string.
fn ssh_key_value(key_ref: &str) -> serde_json::Value {
    key_ref
        .parse::<u64>()
        .map(serde_json::Value::from)
        .unwrap_or_else(|_| serde_json::Value::from(key_ref))
}

fn droplet_to_info(d: &DoDroplet) -> ProviderServerInfo {
    let public_ipv4 = d
        .networks
        .v4
        .iter()
        .find(|n| n.network_type == "public")
        .map(|n| n.ip_address.clone());

    ProviderServerInfo {
        provider_id: d.id.to_string(),
        public_ipv4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_key_value_sends_numeric_id_as_number() {
        assert_eq!(ssh_key_value("12345"), serde_json::json!(12345u64));
    }

    #[test]
    fn ssh_key_value_sends_fingerprint_as_string() {
        let fp = "aa:bb:cc:dd";
        assert_eq!(ssh_key_value(fp), serde_json::json!(fp));
    }

    fn image(distribution: &str, slug: Option<&str>) -> DoImage {
        DoImage {
            slug: slug.map(str::to_string),
            distribution: distribution.to_string(),
        }
    }

    #[test]
    fn select_debian_image_picks_the_newest_major_regardless_of_order() {
        // Debian 13 listed before 12 (shuffled order): 13 wins, not the last
        // element the API returned.
        let images = vec![
            image("Ubuntu", Some("ubuntu-24-04-x64")),
            image("Debian", Some("debian-13-x64")),
            image("Debian", None),
            image("Debian", Some("debian-12-x64")),
        ];
        assert_eq!(
            select_debian_image(images).as_deref(),
            Some("debian-13-x64")
        );
    }

    #[test]
    fn select_debian_image_refuses_anything_below_debian_13() {
        let images = vec![
            image("Debian", Some("debian-12-x64")),
            image("Ubuntu", Some("ubuntu-24-04-x64")),
        ];
        assert_eq!(select_debian_image(images), None);
        assert_eq!(select_debian_image(vec![]), None);
    }
}
