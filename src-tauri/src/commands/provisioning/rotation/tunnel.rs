use super::*;

/// Rotates a tunneled, provisioned server's Cloudflare connector token in the
/// anti-lockout order (see [`crate::domain::servers::provisioning::tunnel_rotation`]):
/// create a replacement tunnel → persist it (capturing the old as the crash anchor)
/// → swap the on-target connector (detached) → confirm the new connector is live →
/// repoint DNS, the SSH hostname's then every tunneled site's → verify through
/// the new tunnel → delete the old tunnel. The old
/// tunnel is destroyed only after a fresh `connect_via` through the new one
/// succeeds, so a failure anywhere leaves the server reachable (or resumable).
///
/// When the blob shows a prior cutover was interrupted (`previous_tunnel_id` set),
/// it reconciles from the live Cloudflare state instead of minting a third tunnel.
pub(super) async fn rotate_tunnel_phase<F>(
    state: &AppState,
    service: &ServerService,
    team_id: &str,
    server_id: &str,
    target_generation: u64,
    cancel: &CancellationToken,
    on_event: &mut F,
) -> std::result::Result<(), ServerError>
where
    F: FnMut(ProvisioningEvent),
{
    use crate::domain::integrations::providers::cloudflare;
    use provisioning::tunnel_rotation;

    // A device that cannot run cloudflared can neither swap nor verify the tunnel;
    // no-op out BEFORE any Cloudflare create or on-target change so a capable
    // device resumes cleanly (the server stays exposed/retryable).
    if !crate::infra::paths::cloudflared_binary_path()
        .map(|p| p.exists())
        .unwrap_or(false)
    {
        return Err(ServerError::Validation(
            "cloudflared binary not found; cannot rotate the tunnel".to_string(),
        ));
    }

    // Re-read the server inside the phase (its SSH keys were just persisted); the
    // connection is routed by the stable hostname, so a slightly stale tunnel id
    // never affects reachability.
    let server = service.get_server(team_id, server_id).await?;
    let tunnel = server
        .tunnel
        .as_ref()
        .ok_or_else(|| ServerError::Validation("server has no tunnel".to_string()))?;
    let creds = service
        .cloudflare_creds_for_tunnel(team_id, server_id)
        .await?;
    let zone_id = tunnel.zone_id.clone();
    let ssh_subdomain = tunnel.ssh_subdomain.clone();
    let ssh_hostname = tunnel.ssh_hostname();
    let dns_record_id = tunnel.dns_record_id.clone().ok_or_else(|| {
        ServerError::Validation("tunnel has no DNS record to repoint".to_string())
    })?;
    let site_hostnames = service.tunneled_site_hostnames(team_id, server_id).await?;
    let run_id = uuid::Uuid::new_v4().to_string();

    // RESUME-RECONCILE: a prior cutover was interrupted after the new tunnel was
    // persisted. Decide from the live Cloudflare connector state, repointing DNS
    // (a server-access-free op) to whichever tunnel currently has a connector.
    if let Some(previous_tunnel_id) = tunnel.previous_tunnel_id.clone() {
        let new_id = tunnel
            .tunnel_id
            .clone()
            .ok_or_else(|| ServerError::Validation("tunnel has no id".to_string()))?;

        if cloudflare::tunnel_has_active_connection(&creds, &new_id).await? {
            // Host already swapped to the new tunnel; just finish the cutover.
            cloudflare::repoint_tunnel_dns(
                &creds,
                &zone_id,
                &dns_record_id,
                &ssh_subdomain,
                &new_id,
            )
            .await?;
            cloudflare::repoint_site_dns(&creds, &site_hostnames, &new_id).await?;
            tunnel_rotation::verify_tunnel(&state.db, &server, cancel).await?;
            best_effort_delete_old_tunnel(&creds, &previous_tunnel_id, &new_id).await;
            return Ok(());
        }

        if cloudflare::tunnel_has_active_connection(&creds, &previous_tunnel_id).await? {
            // Host rolled back to the old connector; repoint DNS back so it stays
            // reachable, then re-run the swap to the persisted new tunnel.
            cloudflare::repoint_tunnel_dns(
                &creds,
                &zone_id,
                &dns_record_id,
                &ssh_subdomain,
                &previous_tunnel_id,
            )
            .await?;
            cloudflare::repoint_site_dns(&creds, &site_hostnames, &previous_tunnel_id).await?;
            let new_token = tunnel.tunnel_token.clone().unwrap_or_default();
            let old_token = tunnel.previous_tunnel_token.clone().unwrap_or_default();
            tunnel_rotation::swap_connector_detached(
                &state.db, &server, &new_token, &old_token, &run_id, on_event,
            )
            .await?;
            tunnel_rotation::await_new_connector(&creds, &new_id, cancel, on_event).await?;
            cloudflare::repoint_tunnel_dns(
                &creds,
                &zone_id,
                &dns_record_id,
                &ssh_subdomain,
                &new_id,
            )
            .await?;
            cloudflare::repoint_site_dns(&creds, &site_hostnames, &new_id).await?;
            tunnel_rotation::verify_tunnel(&state.db, &server, cancel).await?;
            best_effort_delete_old_tunnel(&creds, &previous_tunnel_id, &new_id).await;
            return Ok(());
        }

        return Err(ServerError::Validation(
            "the tunnel connector is offline on both the old and new tunnel; reach the server via the provider console and reprovision".to_string(),
        ));
    }

    // FRESH CUTOVER, driven step-by-step by the canonical anti-lockout plan so the
    // ordering lives in one place and a failed step (the `?` short-circuits) never
    // reaches a later, destructive one.
    let old_tunnel_id = tunnel.tunnel_id.clone();
    let old_token = tunnel.tunnel_token.clone().unwrap_or_default();
    let mut replacement: Option<cloudflare::ReplacementTunnel> = None;

    for step in tunnel_rotation::tunnel_rotation_steps() {
        use tunnel_rotation::TunnelRotationStep as Step;
        match step {
            Step::CreateNewTunnel => {
                // Additive, the old tunnel keeps serving until the cutover.
                on_event(ProvisioningEvent::Progress(
                    "Creating the replacement Cloudflare tunnel…".to_string(),
                ));
                replacement = Some(
                    cloudflare::create_replacement_tunnel(
                        &creds,
                        &server.name,
                        target_generation,
                        &ssh_hostname,
                        server.sshd_port,
                        &site_hostnames,
                    )
                    .await?,
                );
            }
            Step::PersistNewTunnel => {
                // Crash anchor: old ids/token → previous_*, new ones take over.
                let new = replacement_ref(&replacement)?;
                let blob_update = service
                    .persist_rotated_tunnel(
                        team_id,
                        server_id,
                        new.tunnel_id.clone(),
                        new.tunnel_token.clone(),
                    )
                    .await?;
                log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await);
            }
            Step::SwapConnector => {
                // Detached; the session dies when the old connector stops (expected).
                let new = replacement_ref(&replacement)?;
                tunnel_rotation::swap_connector_detached(
                    &state.db,
                    &server,
                    &new.tunnel_token,
                    &old_token,
                    &run_id,
                    on_event,
                )
                .await?;
            }
            Step::AwaitNewConnector => {
                // Confirm the new connector registered before moving any traffic.
                let new = replacement_ref(&replacement)?;
                tunnel_rotation::await_new_connector(&creds, &new.tunnel_id, cancel, on_event)
                    .await?;
            }
            Step::RepointDns => {
                // The security-critical cutover.
                let new = replacement_ref(&replacement)?;
                on_event(ProvisioningEvent::Progress(
                    "Repointing the tunnel hostname to the new tunnel…".to_string(),
                ));
                cloudflare::repoint_tunnel_dns(
                    &creds,
                    &zone_id,
                    &dns_record_id,
                    &ssh_subdomain,
                    &new.tunnel_id,
                )
                .await?;
                cloudflare::repoint_site_dns(&creds, &site_hostnames, &new.tunnel_id).await?;
            }
            Step::VerifyNewTunnel => {
                // Prove the full new path before destroying anything.
                tunnel_rotation::verify_tunnel(&state.db, &server, cancel).await?;
            }
            Step::DeleteOldTunnel => {
                // Best-effort; fully invalidates the old connector token.
                if let Some(old_id) = &old_tunnel_id {
                    let new = replacement_ref(&replacement)?;
                    best_effort_delete_old_tunnel(&creds, old_id, &new.tunnel_id).await;
                }
            }
        }
    }

    Ok(())
}

/// Borrows the replacement tunnel created by the `CreateNewTunnel` step. The step
/// order guarantees it is present by the time any later step runs; the error is a
/// defensive guard, never expected to fire.
fn replacement_ref(
    replacement: &Option<crate::domain::integrations::providers::cloudflare::ReplacementTunnel>,
) -> std::result::Result<
    &crate::domain::integrations::providers::cloudflare::ReplacementTunnel,
    ServerError,
> {
    replacement.as_ref().ok_or_else(|| {
        ServerError::Validation("internal: replacement tunnel not created".to_string())
    })
}

/// Best-effort deletion of a rotated-out tunnel, guarded against ever deleting
/// what is now the live tunnel (a concurrent merge could converge `tunnel_id` back
/// onto `old_id`). A failure never un-settles the rotation, once DNS points at the
/// new tunnel, no traffic reaches the old one, so a lingering old tunnel is
/// security-neutral until it is reaped.
async fn best_effort_delete_old_tunnel(
    creds: &crate::domain::integrations::credentials::IntegrationCredentials,
    old_id: &str,
    current_id: &str,
) {
    use crate::domain::integrations::providers::cloudflare;
    if old_id == current_id {
        return;
    }
    if let Err(e) = cloudflare::delete_tunnel_by_id(creds, old_id).await {
        log::warn!("[Rotation] Best-effort old tunnel deletion failed for {old_id}: {e}");
    }
}
