//! Centralized service port fetching for Caddyfile generation.

use sqlx::SqlitePool;

/// Ports of optional singleton services, used for Caddyfile generation.
pub struct ServicePorts {
    pub reverb: Option<u16>,
    pub garage_s3: Option<u16>,
    pub typesense: Option<u16>,
}

async fn get_port<C>(
    name: &str,
    config: impl std::future::Future<Output = crate::domain::services::error::Result<Option<C>>>,
    extract: impl FnOnce(C) -> u16,
) -> Option<u16> {
    match config.await {
        Ok(Some(c)) => Some(extract(c)),
        Ok(None) => None,
        Err(e) => {
            log::debug!("[Ports] Failed to fetch {} config: {}", name, e);
            None
        }
    }
}

/// Fetches ports from all singleton service repositories.
/// Errors are logged at debug level so that Caddyfile generation never fails
/// due to a single service's DB issue.
pub async fn fetch_service_ports(pool: &SqlitePool) -> ServicePorts {
    let reverb = get_port(
        "Reverb",
        super::super::reverb::repository::get_config(pool),
        |c| c.port,
    )
    .await;
    let garage_s3 = get_port(
        "Garage",
        super::super::garage::repository::get_config(pool),
        |c| c.s3_port,
    )
    .await;
    let typesense = get_port(
        "Typesense",
        super::super::typesense::repository::get_config(pool),
        |c| c.port,
    )
    .await;
    ServicePorts {
        reverb,
        garage_s3,
        typesense,
    }
}
