//! Vultr cloud provider implementation.

use serde::Deserialize;

use super::{ListPage, api_delete, api_get, api_post, fetch_all};
use crate::domain::integrations::model::IntegrationType;
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::servers::model::{
    CreateServerParams, ProviderServerInfo, ServerRegion, ServerSize, ServerSpecs, SshKeyRef,
};

const BASE_URL: &str = IntegrationType::VULTR_API_BASE;

pub struct VultrProvider;

// ---------------------------------------------------------------------------
// API response types
// ---------------------------------------------------------------------------

/// Vultr paginates with a cursor under `meta.links.next` (empty on the last page).
#[derive(Deserialize, Default)]
struct VtMeta {
    #[serde(default)]
    links: VtLinks,
}

#[derive(Deserialize, Default)]
struct VtLinks {
    #[serde(default)]
    next: String,
}

#[derive(Deserialize)]
struct RegionsResponse {
    regions: Vec<VtRegion>,
    #[serde(default)]
    meta: VtMeta,
}

#[derive(Deserialize)]
struct VtRegion {
    id: String,
    city: String,
    country: String,
}

#[derive(Deserialize)]
struct PlansResponse {
    plans: Vec<VtPlan>,
    #[serde(default)]
    meta: VtMeta,
}

#[derive(Deserialize)]
struct VtPlan {
    id: String,
    vcpu_count: u32,
    ram: u64,
    disk: u64,
    monthly_cost: f64,
    locations: Vec<String>,
}

#[derive(Deserialize)]
struct OsListResponse {
    os: Vec<VtOs>,
    #[serde(default)]
    meta: VtMeta,
}

impl ListPage<VtRegion> for RegionsResponse {
    fn into_items(self) -> Vec<VtRegion> {
        self.regions
    }
    fn next_url(&self, base: &str, query: &str) -> Option<String> {
        next_cursor_url(base, query, &self.meta.links.next)
    }
}

impl ListPage<VtPlan> for PlansResponse {
    fn into_items(self) -> Vec<VtPlan> {
        self.plans
    }
    fn next_url(&self, base: &str, query: &str) -> Option<String> {
        next_cursor_url(base, query, &self.meta.links.next)
    }
}

impl ListPage<VtOs> for OsListResponse {
    fn into_items(self) -> Vec<VtOs> {
        self.os
    }
    fn next_url(&self, base: &str, query: &str) -> Option<String> {
        next_cursor_url(base, query, &self.meta.links.next)
    }
}

/// Builds the next-page URL from a Vultr cursor, or `None` when it's empty.
fn next_cursor_url(base: &str, query: &str, cursor: &str) -> Option<String> {
    (!cursor.is_empty()).then(|| format!("{base}{query}&cursor={cursor}"))
}

#[derive(Deserialize)]
struct VtOs {
    id: u64,
    family: String,
    /// Display name carrying the version, e.g. "Debian 13 x64 (trixie)".
    name: String,
}

#[derive(Deserialize)]
struct SshKeyResponse {
    ssh_key: VtSshKey,
}

#[derive(Deserialize)]
struct VtSshKey {
    id: String,
}

#[derive(Deserialize)]
struct CreateInstanceResponse {
    instance: VtInstance,
}

#[derive(Deserialize)]
struct VtInstance {
    id: String,
    main_ip: String,
}

// ---------------------------------------------------------------------------
// Implementation
// ---------------------------------------------------------------------------

impl VultrProvider {
    pub async fn list_regions(&self, token: &str) -> Result<Vec<ServerRegion>> {
        let regions: Vec<VtRegion> = fetch_all::<VtRegion, RegionsResponse>(
            token,
            &format!("{BASE_URL}/regions"),
            "?per_page=500",
            "Vultr list regions",
        )
        .await?;

        Ok(regions
            .into_iter()
            .map(|r| ServerRegion {
                slug: r.id,
                display_name: format!("{}, {}", r.city, r.country),
            })
            .collect())
    }

    pub async fn list_sizes(&self, token: &str) -> Result<Vec<ServerSize>> {
        let plans: Vec<VtPlan> = fetch_all::<VtPlan, PlansResponse>(
            token,
            &format!("{BASE_URL}/plans"),
            "?per_page=500",
            "Vultr list plans",
        )
        .await?;

        Ok(plans
            .into_iter()
            .map(|p| ServerSize {
                slug: p.id.clone(),
                display_name: p.id,
                specs: ServerSpecs {
                    vcpus: p.vcpu_count,
                    memory_mb: p.ram,
                    disk_gb: p.disk,
                },
                price_monthly: p.monthly_cost,
                available_regions: p.locations,
            })
            .collect())
    }

    pub async fn get_latest_debian_image(&self, token: &str, _size_slug: &str) -> Result<String> {
        let os: Vec<VtOs> = fetch_all::<VtOs, OsListResponse>(
            token,
            &format!("{BASE_URL}/os"),
            "?per_page=500",
            "Vultr list OS",
        )
        .await?;

        select_debian_os(os).ok_or_else(|| {
            ServerError::CloudProvider(format!(
                "No Debian {}+ OS found on Vultr",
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
        let body = serde_json::json!({ "name": name, "ssh_key": public_key });
        let resp: SshKeyResponse = api_post(
            token,
            format!("{BASE_URL}/ssh-keys"),
            &body,
            "Vultr register SSH key",
        )
        .await?;

        Ok(SshKeyRef {
            create_value: resp.ssh_key.id.clone(),
            registered_id: Some(resp.ssh_key.id),
        })
    }

    pub async fn create_server(&self, params: CreateServerParams) -> Result<ProviderServerInfo> {
        let mut body = serde_json::json!({
            "label": params.name,
            "region": params.region_slug,
            "plan": params.size_slug,
            "os_id": params.image.parse::<u64>().map_err(|e|
                ServerError::CloudProvider(format!("Invalid Vultr OS ID: {e}"))
            )?,
        });
        if let Some(key_ref) = &params.ssh_key_ref {
            body["sshkey_id"] = serde_json::json!([key_ref]);
        }

        let resp: CreateInstanceResponse = api_post(
            &params.token,
            format!("{BASE_URL}/instances"),
            &body,
            "Vultr create instance",
        )
        .await?;

        Ok(instance_to_info(&resp.instance))
    }

    pub async fn get_server_ip(&self, token: &str, provider_id: &str) -> Result<Option<String>> {
        let resp: CreateInstanceResponse = api_get(
            token,
            format!("{BASE_URL}/instances/{provider_id}"),
            "Vultr get instance",
        )
        .await?;

        Ok(instance_to_info(&resp.instance).public_ipv4)
    }

    pub async fn delete_server(&self, token: &str, provider_id: &str) -> Result<()> {
        api_delete(
            token,
            format!("{BASE_URL}/instances/{provider_id}"),
            "Vultr delete instance",
        )
        .await
    }

    pub async fn delete_ssh_key(&self, token: &str, key_id: &str) -> Result<()> {
        api_delete(
            token,
            format!("{BASE_URL}/ssh-keys/{key_id}"),
            "Vultr delete SSH key",
        )
        .await
    }
}

fn instance_to_info(i: &VtInstance) -> ProviderServerInfo {
    let ip = if i.main_ip == "0.0.0.0" {
        None
    } else {
        Some(i.main_ip.clone())
    };

    ProviderServerInfo {
        provider_id: i.id.clone(),
        public_ipv4: ip,
    }
}

/// Picks the newest supported Debian OS id by major version parsed from the
/// display name (e.g. `Debian 13 x64 (trixie)`), never by the API's list
/// order.
fn select_debian_os(os: Vec<VtOs>) -> Option<String> {
    super::pick_newest_debian(os.into_iter().filter_map(|o| {
        if !o.family.eq_ignore_ascii_case("debian") {
            return None;
        }
        let major = super::debian_major(&o.name)?;
        Some((major, o.id.to_string()))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(id: u64, family: &str, name: &str) -> VtOs {
        VtOs {
            id,
            family: family.to_string(),
            name: name.to_string(),
        }
    }

    #[test]
    fn select_debian_os_picks_the_newest_major_regardless_of_order() {
        // Debian 13 listed before 12 (shuffled order): 13 wins, not the last
        // element the API returned.
        let list = vec![
            os(2136, "debian", "Debian 13 x64 (trixie)"),
            os(477, "debian", "Debian 12 x64 (bookworm)"),
            os(1743, "ubuntu", "Ubuntu 24.04 LTS x64"),
        ];
        assert_eq!(select_debian_os(list).as_deref(), Some("2136"));
    }

    #[test]
    fn select_debian_os_refuses_anything_below_debian_13() {
        let list = vec![
            os(477, "debian", "Debian 12 x64 (bookworm)"),
            os(1743, "ubuntu", "Ubuntu 24.04 LTS x64"),
        ];
        assert_eq!(select_debian_os(list), None);
        assert_eq!(select_debian_os(vec![]), None);
    }
}
