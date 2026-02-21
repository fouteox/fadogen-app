//! Bunny.net credential validation.

use super::{api_client, send_validated};
use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::domain::integrations::model::IntegrationType;
use crate::error::Result;

const BASE_URL: &str = IntegrationType::BUNNY_API_BASE;

pub async fn validate(creds: &IntegrationCredentials) -> Result<()> {
    let api_key = creds.as_api_key()?;

    let client = api_client()?;
    send_validated(
        client
            .get(format!("{BASE_URL}/dnszone"))
            .header("AccessKey", api_key),
        "Bunny credential validation",
    )
    .await?;
    Ok(())
}
