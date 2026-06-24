//! Tauri commands for VPS provisioning.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use parking_lot::Mutex;
use tauri::State;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::commands::teams::{broadcast_and_notify, require_current_team_id, service_with_key};
use crate::domain::integrations::error::IntegrationError;
use crate::domain::servers::provisioning::post_provision::{self, SecretFile};
use crate::domain::servers::provisioning::service::MANAGED_USER;
use crate::domain::servers::provisioning::{self, model::ProvisioningEvent};
use crate::domain::servers::service::ServerService;
use crate::domain::settings::repository as settings_repo;
use crate::domain::teams::model::ServerStatus;
use crate::error::Result;
use crate::shared::constants::events;
use crate::shared::events as ev;

/// Playbook that adds/updates a Traefik DNS provider on a provisioned server.
const ADD_DNS_PROVIDER_PLAYBOOK: &str = "playbooks/add-dns-provider.yml";

/// Registers an in-flight provisioning run and frees the slot when dropped.
///
/// Holding one of these is what makes a server's provisioning single-flight:
/// [`ProvisioningGuard::register`] rejects a second run for the same server while
/// one is in flight, and the `Drop` impl removes the registration on every exit
/// path (success, error, cancellation, or panic) so the slot never stays stuck.
struct ProvisioningGuard {
    runs: Arc<Mutex<HashMap<String, CancellationToken>>>,
    server_id: String,
}

impl ProvisioningGuard {
    /// Reserves the run slot for `server_id`, returning the guard and the
    /// cancellation token to hand to the runner. Errors if a run is already in
    /// flight for that server, leaving the existing run (and its token) intact.
    fn register(
        runs: &Arc<Mutex<HashMap<String, CancellationToken>>>,
        server_id: &str,
    ) -> Result<(Self, CancellationToken)> {
        let token = CancellationToken::new();
        {
            let mut guard = runs.lock();
            if guard.contains_key(server_id) {
                return Err(IntegrationError::InvalidInput(
                    "A provisioning run is already in progress for this server".to_string(),
                )
                .into());
            }
            guard.insert(server_id.to_string(), token.clone());
        }
        Ok((
            Self {
                runs: runs.clone(),
                server_id: server_id.to_string(),
            },
            token,
        ))
    }
}

impl Drop for ProvisioningGuard {
    fn drop(&mut self) {
        self.runs.lock().remove(&self.server_id);
    }
}

/// Provisions a server: installs the Ansible runtime + roles on the target,
/// always creates the dedicated `deploy` user with the server's managed key,
/// hardens the server, then records the managed user. Progress and logs stream
/// via `provisioning:progress` / `provisioning:log` events.
#[tauri::command]
#[specta::specta]
pub async fn provision_server(server_id: String, state: State<'_, AppState>) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let service = ServerService::new(service_with_key(&state)?);

    // Reserve the run slot before touching the blob, so a concurrent invocation
    // for the same server is rejected without ever flipping the status twice.
    let (_run_guard, cancel) = ProvisioningGuard::register(&state.provisioning, &server_id)?;

    // Reflect the in-flight state in the blob so the UI and peers see it.
    let blob_update = service
        .set_server_status(&team_id, &server_id, ServerStatus::Provisioning)
        .await?;
    broadcast_and_notify(&state, &team_id, Some(blob_update)).await;

    // Materialize the Cloudflare tunnel (create it via the API) if one was
    // requested but not yet created. Done here, while the initial credentials
    // still work, so the connector token is ready before the playbooks run.
    match service
        .materialize_tunnel_if_needed(&team_id, &server_id)
        .await
    {
        Ok(Some(blob_update)) => broadcast_and_notify(&state, &team_id, Some(blob_update)).await,
        Ok(None) => {}
        Err(e) => {
            if let Ok(blob_update) = service
                .set_server_status(&team_id, &server_id, ServerStatus::Failed)
                .await
            {
                broadcast_and_notify(&state, &team_id, Some(blob_update)).await;
            }
            return Err(e.into());
        }
    }

    let server = service.get_server(&team_id, &server_id).await?;

    let emitter = state.emitter.clone();
    let event_server_id = server_id.clone();
    let result =
        provisioning::service::provision(&state.db, server, cancel, move |event| match event {
            ProvisioningEvent::Progress(progress) => emitter.emit_serialized(
                events::PROVISIONING_PROGRESS,
                &ev::ProvisioningProgress {
                    server_id: event_server_id.clone(),
                    progress,
                },
            ),
            ProvisioningEvent::Log(line) => emitter.emit_serialized(
                events::PROVISIONING_LOG,
                &ev::ProvisioningLog {
                    server_id: event_server_id.clone(),
                    line,
                },
            ),
        })
        .await;

    let managed_username = match result {
        Ok(username) => username,
        Err(e) => {
            // Surface the failure in the blob; the server can be provisioned again.
            if let Ok(blob_update) = service
                .set_server_status(&team_id, &server_id, ServerStatus::Failed)
                .await
            {
                broadcast_and_notify(&state, &team_id, Some(blob_update)).await;
            }
            return Err(e.into());
        }
    };

    // Commit on success: future operations connect as the managed user via the
    // dedicated managed key (root login and password auth are now disabled).
    let blob_update = service
        .mark_provisioned(&team_id, &server_id, managed_username)
        .await?;
    broadcast_and_notify(&state, &team_id, Some(blob_update)).await;

    Ok(())
}

/// Configures (adds/rotates) a Traefik DNS provider on an already-provisioned
/// server so it can obtain Let's Encrypt certificates via the DNS-01 challenge.
///
/// Reconnects as `admin` (directly or through the tunnel), re-uploads the bundle
/// and runs `add-dns-provider.yml`. The provider is **derived from `integration`'s
/// authoritative DNS** (its lego code); its API token is staged in a 0600 file,
/// never on argv. Progress/logs stream over the same provisioning events.
///
/// Rejected for tunneled servers (Cloudflare terminates TLS at its edge, so no
/// resolver is needed) and for servers that aren't provisioned yet.
#[tauri::command]
#[specta::specta]
pub async fn configure_server_dns_provider(
    server_id: String,
    integration_id: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let service = ServerService::new(service_with_key(&state)?);

    let server = service.get_server(&team_id, &server_id).await?;

    if server.managed_username.is_none() {
        return Err(IntegrationError::InvalidInput(
            "Server must be provisioned before configuring a DNS provider".to_string(),
        )
        .into());
    }
    if server.tunnel.is_some() {
        return Err(IntegrationError::InvalidInput(
            "Tunneled servers terminate TLS at Cloudflare's edge and need no DNS provider"
                .to_string(),
        )
        .into());
    }

    let acme_email = settings_repo::get_acme_email(&state.db)
        .await?
        .filter(|email| !email.trim().is_empty())
        .ok_or_else(|| {
            IntegrationError::InvalidInput(
                "Set an ACME email in Settings before configuring a DNS provider".to_string(),
            )
        })?;

    let (lego_code, token) = service
        .dns_provider_token(&team_id, &integration_id)
        .await?;

    // Pass the full desired provider list (existing ∪ new) so the rebuilt Traefik
    // config keeps every previously configured resolver.
    let mut providers = server.traefik_dns_providers.clone();
    if !providers.contains(&lego_code) {
        providers.push(lego_code.clone());
    }
    providers.sort();

    let mut vars = BTreeMap::new();
    vars.insert("dns_providers".to_string(), providers.join(","));
    vars.insert("provider_name".to_string(), lego_code.clone());
    vars.insert("acme_email".to_string(), acme_email);
    vars.insert("has_cloudflare_tunnel".to_string(), "false".to_string());
    // Traefik's stack files live in the managed (deploy) user's home, even though
    // the playbook connects and escalates as admin.
    vars.insert("ansible_user".to_string(), MANAGED_USER.to_string());

    let secret_files = [SecretFile {
        relative_path: ".dns-token".to_string(),
        contents: token,
        var_name: "provider_token_file".to_string(),
    }];

    let cancel = CancellationToken::new();
    let emitter = state.emitter.clone();
    let event_server_id = server_id.clone();
    post_provision::run_playbooks_as_admin(
        &state.db,
        &server,
        &[ADD_DNS_PROVIDER_PLAYBOOK],
        &vars,
        &secret_files,
        &cancel,
        &mut |event| match event {
            ProvisioningEvent::Progress(progress) => emitter.emit_serialized(
                events::PROVISIONING_PROGRESS,
                &ev::ProvisioningProgress {
                    server_id: event_server_id.clone(),
                    progress,
                },
            ),
            ProvisioningEvent::Log(line) => emitter.emit_serialized(
                events::PROVISIONING_LOG,
                &ev::ProvisioningLog {
                    server_id: event_server_id.clone(),
                    line,
                },
            ),
        },
    )
    .await?;

    // Commit on success so the resolver is remembered for future runs.
    let blob_update = service
        .add_traefik_dns_provider(&team_id, &server_id, lego_code)
        .await?;
    broadcast_and_notify(&state, &team_id, Some(blob_update)).await;

    Ok(())
}

/// Re-provisions an already-provisioned server: reconnects as the privileged
/// `admin` identity (the initial credentials were wiped at first provisioning)
/// and re-runs the provisioning playbooks (idempotent). Progress/logs stream over
/// the same provisioning events; cancellable via [`cancel_provisioning`].
///
/// The server's status is set to `Provisioning` during the run and restored to
/// `Ready` afterward (success or failure) — re-provisioning never undoes the
/// provisioned fact, so it never reverts to `Failed`.
#[tauri::command]
#[specta::specta]
pub async fn reprovision_server(server_id: String, state: State<'_, AppState>) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let service = ServerService::new(service_with_key(&state)?);

    let server = service.get_server(&team_id, &server_id).await?;
    if server.managed_username.is_none() {
        return Err(IntegrationError::InvalidInput(
            "Server is not provisioned yet — provision it first".to_string(),
        )
        .into());
    }

    // Reserve the run slot up front; rejects re-entry while a provision or another
    // reprovision is already in flight for this server (both share the map).
    let (_run_guard, cancel) = ProvisioningGuard::register(&state.provisioning, &server_id)?;

    // Re-rendering existing Traefik DNS resolvers needs the ACME email (the
    // global setting used when the providers were configured).
    let acme_email = settings_repo::get_acme_email(&state.db).await?;

    if let Ok(blob_update) = service
        .set_server_status(&team_id, &server_id, ServerStatus::Provisioning)
        .await
    {
        broadcast_and_notify(&state, &team_id, Some(blob_update)).await;
    }

    let emitter = state.emitter.clone();
    let event_server_id = server_id.clone();
    let result =
        provisioning::service::reprovision(&state.db, server, acme_email, cancel, move |event| {
            match event {
                ProvisioningEvent::Progress(progress) => emitter.emit_serialized(
                    events::PROVISIONING_PROGRESS,
                    &ev::ProvisioningProgress {
                        server_id: event_server_id.clone(),
                        progress,
                    },
                ),
                ProvisioningEvent::Log(line) => emitter.emit_serialized(
                    events::PROVISIONING_LOG,
                    &ev::ProvisioningLog {
                        server_id: event_server_id.clone(),
                        line,
                    },
                ),
            }
        })
        .await;

    // Re-provisioning doesn't change the provisioned fact: restore Ready whatever
    // the outcome (the error, if any, surfaces through the returned Result).
    if let Ok(blob_update) = service
        .set_server_status(&team_id, &server_id, ServerStatus::Ready)
        .await
    {
        broadcast_and_notify(&state, &team_id, Some(blob_update)).await;
    }

    result?;
    Ok(())
}

/// Cancels an in-flight provisioning run for `server_id`, if any.
#[tauri::command]
#[specta::specta]
pub async fn cancel_provisioning(server_id: String, state: State<'_, AppState>) -> Result<()> {
    if let Some(token) = state.provisioning.lock().get(&server_id) {
        token.cancel();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_runs() -> Arc<Mutex<HashMap<String, CancellationToken>>> {
        Arc::new(Mutex::new(HashMap::new()))
    }

    #[test]
    fn register_rejects_concurrent_run_for_same_server() {
        let runs = empty_runs();

        // First run registers and occupies the slot.
        let (guard, _token) =
            ProvisioningGuard::register(&runs, "server-1").expect("first run should register");
        assert!(runs.lock().contains_key("server-1"));

        // A second run for the same server while the first is in flight is rejected.
        let second = ProvisioningGuard::register(&runs, "server-1");
        assert!(
            second.is_err(),
            "re-entry for the same server must be rejected"
        );

        // A different server is unaffected.
        let (_guard2, _token2) =
            ProvisioningGuard::register(&runs, "server-2").expect("other server should register");

        // Dropping the first guard frees its slot, allowing a later run.
        drop(guard);
        assert!(!runs.lock().contains_key("server-1"));
        let (_guard3, _token3) = ProvisioningGuard::register(&runs, "server-1")
            .expect("slot should be free after the first guard drops");
    }

    #[test]
    fn register_token_shares_cancellation_with_stored_token() {
        let runs = empty_runs();
        let (_guard, token) =
            ProvisioningGuard::register(&runs, "server-1").expect("run should register");

        // Cancelling via the stored token (as `cancel_provisioning` does) cancels
        // the token handed to the runner — they share one cancellation source.
        runs.lock().get("server-1").expect("token stored").cancel();
        assert!(token.is_cancelled());
    }
}
