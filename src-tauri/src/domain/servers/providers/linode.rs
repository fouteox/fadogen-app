//! Linode (Akamai) cloud provider implementation.

use serde::Deserialize;

use super::{ListPage, api_delete, api_get, api_post, fetch_all};
use crate::domain::integrations::model::IntegrationType;
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::servers::model::{
    CreateServerParams, ProviderServerInfo, ServerRegion, ServerSize, ServerSpecs, SshKeyRef,
};

const BASE_URL: &str = IntegrationType::LINODE_API_BASE;

pub struct LinodeProvider;

// ---------------------------------------------------------------------------
// API response types
// ---------------------------------------------------------------------------

/// Linode paginates with `page`/`pages` counters.
#[derive(Deserialize)]
struct PaginatedResponse<T> {
    data: Vec<T>,
    #[serde(default)]
    page: u32,
    #[serde(default)]
    pages: u32,
}

impl<T> ListPage<T> for PaginatedResponse<T> {
    fn into_items(self) -> Vec<T> {
        self.data
    }
    fn next_url(&self, base: &str, query: &str) -> Option<String> {
        (self.page < self.pages).then(|| format!("{base}{query}&page={}", self.page + 1))
    }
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
}

#[derive(Deserialize)]
struct LnPrice {
    monthly: Option<f64>,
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
        let regions: Vec<LnRegion> = fetch_all::<LnRegion, PaginatedResponse<LnRegion>>(
            token,
            &format!("{BASE_URL}/regions"),
            "?page_size=500",
            "Linode list regions",
        )
        .await?;

        Ok(regions
            .into_iter()
            .map(|r| ServerRegion {
                slug: r.id,
                display_name: format!("{} ({})", r.label, r.country),
            })
            .collect())
    }

    pub async fn list_sizes(&self, token: &str) -> Result<Vec<ServerSize>> {
        let types: Vec<LnType> = fetch_all::<LnType, PaginatedResponse<LnType>>(
            token,
            &format!("{BASE_URL}/linode/types"),
            "?page_size=500",
            "Linode list types",
        )
        .await?;

        Ok(types
            .into_iter()
            .map(|t| ServerSize {
                slug: t.id,
                display_name: t.label,
                specs: ServerSpecs {
                    vcpus: t.vcpus,
                    memory_mb: t.memory,
                    disk_gb: t.disk / 1024,
                },
                price_monthly: t.price.monthly.unwrap_or(0.0),
                // Linode types are available across all regions; the API's
                // `region_prices` lists only price *overrides*, not availability.
                // Leave empty so the UI offers every type in every region.
                available_regions: Vec::new(),
            })
            .collect())
    }

    pub async fn get_latest_debian_image(&self, token: &str, _size_slug: &str) -> Result<String> {
        let images: Vec<LnImage> = fetch_all::<LnImage, PaginatedResponse<LnImage>>(
            token,
            &format!("{BASE_URL}/images"),
            "?page_size=500",
            "Linode list images",
        )
        .await?;

        select_debian_image(images).ok_or_else(|| {
            ServerError::CloudProvider(format!(
                "No Debian {}+ image found on Linode",
                super::MIN_DEBIAN_MAJOR
            ))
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

/// Picks the newest supported Debian image id by major version parsed from
/// the id (e.g. `linode/debian13`), never by the API's list order.
fn select_debian_image(images: Vec<LnImage>) -> Option<String> {
    super::pick_newest_debian(images.into_iter().filter_map(|i| {
        if !i
            .vendor
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case("debian"))
        {
            return None;
        }
        let major = super::debian_major(&i.id)?;
        Some((major, i.id))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(id: &str, vendor: Option<&str>) -> LnImage {
        LnImage {
            id: id.to_string(),
            vendor: vendor.map(str::to_string),
        }
    }

    #[test]
    fn select_debian_image_picks_the_newest_major_regardless_of_order() {
        // Debian 13 buried between 12 and non-Debian entries (shuffled
        // order): 13 wins, not the last element the API returned.
        let images = vec![
            image("linode/debian13", Some("Debian")),
            image("linode/ubuntu24.04", Some("Ubuntu")),
            image("linode/debian12", Some("Debian")),
            image("linode/private-thing", None),
        ];
        assert_eq!(
            select_debian_image(images).as_deref(),
            Some("linode/debian13")
        );
    }

    #[test]
    fn select_debian_image_refuses_anything_below_debian_13() {
        let images = vec![
            image("linode/debian12", Some("Debian")),
            image("linode/ubuntu24.04", Some("Ubuntu")),
        ];
        assert_eq!(select_debian_image(images), None);
        assert_eq!(select_debian_image(vec![]), None);
    }
}
