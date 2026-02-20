//! Bunny.net credential validation.

use super::{http_client, send_validated};
use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::error::Result;

pub async fn validate(creds: &IntegrationCredentials) -> Result<()> {
    let api_key = creds.as_api_key()?;

    let client = http_client()?;
    send_validated(
        client
            .get("https://api.bunny.net/dnszone")
            .header("AccessKey", api_key),
        "Bunny credential validation",
    )
    .await?;
    Ok(())
}
