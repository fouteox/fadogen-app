use super::*;
use crate::domain::servers::model::{ProviderServerInfo, SshKeyRef};
use crate::domain::servers::providers::ServerCreator;

/// Return the server and the provider key that must follow its lifecycle.
/// Providers that inline the public key have nothing to unregister.
pub(super) async fn create(
    provider: &impl ServerCreator,
    token: &str,
    params: &AddProviderServerParams,
    public_key: &str,
) -> Result<(ProviderServerInfo, Option<String>)> {
    let image = provider
        .get_latest_debian_image(token, &params.size_slug)
        .await?;
    let key_name = format!("fadogen-{}", uuid::Uuid::new_v4().simple());
    let SshKeyRef {
        create_value,
        registered_id,
    } = provider
        .register_ssh_key(token, &key_name, public_key)
        .await?;
    let result = provider
        .create_server(CreateServerParams {
            token: token.to_owned(),
            name: params.name.clone(),
            region_slug: params.region_slug.clone(),
            size_slug: params.size_slug.clone(),
            image,
            ssh_key_ref: Some(create_value),
        })
        .await;
    if result.is_err()
        && let Some(key_id) = &registered_id
        && let Err(e) = provider.delete_ssh_key(token, key_id).await
    {
        log::warn!("[Servers] Failed to clean up orphan SSH key: {e}");
    }
    result.map(|server| (server, registered_id))
}
#[cfg(test)]
mod tests;
