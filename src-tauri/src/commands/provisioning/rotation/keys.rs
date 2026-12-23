use super::*;

/// Runs the SSH-key rotation phase for a provisioned server: deploy the fresh
/// `deploy`+`admin` keypairs alongside the old ones and verify them, persist them
/// to the blob (the crash-safe point, done *before* the purge), then purge the
/// old keys. Re-reads the server itself rather than taking it as an argument, so it
/// works the same whether it runs first (fresh path) or after the tunnel reconcile
/// (resume path). Errors propagate to the caller, which records the failure; the
/// generation is not advanced here.
pub(super) async fn run_ssh_rotation<F>(
    state: &AppState,
    service: &ServerService,
    team_id: &str,
    server_id: &str,
    cancel: &CancellationToken,
    on_event: &mut F,
) -> std::result::Result<(), ServerError>
where
    F: FnMut(ProvisioningEvent),
{
    let server = service.get_server(team_id, server_id).await?;

    // Resume cleanup. A prior run that persisted new keys but was interrupted
    // before (or during) its purge left crash anchors: the public halves of the
    // keys it still owes the host a removal of. Purge those FIRST, connecting with
    // the current (already-deployed, verified) admin key, so a retry can never
    // orphan a removed member's old keys (they must never be re-derived from the
    // now-rotated keys). Only once they are gone is the anchor overwritten by the
    // fresh rotation below; a failure here aborts before that overwrite, so the
    // anchored keys survive to the next retry.
    let stale_managed = server.previous_managed_public.clone();
    let stale_admin = server.previous_admin_public.clone();
    if stale_managed.is_some() || stale_admin.is_some() {
        provisioning::key_rotation::purge_old_keys(
            &state.db,
            &server,
            stale_managed.as_deref().unwrap_or_default(),
            stale_admin.as_deref().unwrap_or_default(),
            cancel,
            on_event,
        )
        .await?;
    }

    // Capture the CURRENT keys to revoke BEFORE they are replaced, so the purge
    // removes exactly these (and never a concurrent peer's freshly-added new key).
    let current_managed_public = server.managed_public_key.clone().unwrap_or_default();
    let current_admin_public = server.admin_public_key.clone().unwrap_or_default();

    // Deploy the new keys alongside the old ones and verify them.
    let keys =
        provisioning::key_rotation::deploy_new_keys(&state.db, &server, cancel, on_event).await?;

    // Persist the verified new keys, and anchor the keys they must purge, BEFORE
    // the purge, so a crash leaves the blob holding a key that still authenticates
    // (no lockout) and a retry still knows which old keys to remove (no orphan).
    let blob_update = service
        .persist_rotated_keys(
            team_id,
            server_id,
            current_managed_public.clone(),
            current_admin_public.clone(),
            keys,
        )
        .await?;
    log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await);

    // Re-fetch the server so the purge connects with the now-persisted new key.
    let server = service.get_server(team_id, server_id).await?;
    provisioning::key_rotation::purge_old_keys(
        &state.db,
        &server,
        &current_managed_public,
        &current_admin_public,
        cancel,
        on_event,
    )
    .await
}

/// Rotates the **bootstrap (root) key** of an unprovisioned cloud server, Phase D.
/// Connects as root directly on port 22 (the host isn't hardened yet) with the OLD
/// bootstrap key, deploys a fresh root key alongside it and verifies it, persists
/// it to the blob (the crash-safe point, done *before* the purge, so `provision()`
/// and the purge always have a connectable key), purges the old root key, then
/// cleans up the provider-side registered key (best-effort). Re-reads the server
/// itself so it works the same whether it runs alone or after a tunnel teardown.
/// Errors propagate to the caller, which records the failure; the generation is not
/// advanced here.
pub(super) async fn rotate_bootstrap_phase<F>(
    state: &AppState,
    service: &ServerService,
    team_id: &str,
    server_id: &str,
    cancel: &CancellationToken,
    on_event: &mut F,
) -> std::result::Result<(), ServerError>
where
    F: FnMut(ProvisioningEvent),
{
    let server = service.get_server(team_id, server_id).await?;

    // Resume cleanup. A prior run that persisted a new key but was interrupted
    // before (or during) its purge left a crash anchor: the public half of the key
    // it still owes the host a removal of. Purge that key FIRST, connecting with
    // the current (already-deployed, verified) key, so a retry can never orphan a
    // removed member's old root key (it must never be re-derived from the now-
    // rotated `initial_private_key`). Only once it is gone is the anchor overwritten
    // by the fresh rotation below; a failure here aborts before that overwrite, so
    // the anchored key survives to the next retry.
    if let Some(stale_public) = server.previous_initial_public.clone() {
        provisioning::bootstrap_rotation::purge_old_bootstrap_key(
            &state.db,
            &server,
            &stale_public,
            cancel,
            on_event,
        )
        .await?;
    }

    // Fresh rotation of the current bootstrap key. Capture its public half (the key
    // to purge) before it is replaced.
    let current_private = server.initial_private_key.clone().ok_or_else(|| {
        ServerError::Validation("server has no bootstrap key to rotate".to_string())
    })?;
    let current_public = crate::infra::ssh::public_key_from_private(&current_private)?;

    // Deploy the new root key alongside the old one and verify it authenticates.
    let new = provisioning::bootstrap_rotation::deploy_new_bootstrap_key(
        &state.db, &server, cancel, on_event,
    )
    .await?;

    // Persist the verified new key, and anchor the key it must purge, BEFORE the
    // purge, so a crash leaves the blob holding a connectable key (no lockout) and a
    // retry still knows which old key to remove (no orphan).
    let blob_update = service
        .persist_rotated_bootstrap(
            team_id,
            server_id,
            current_public.clone(),
            new.private_openssh,
        )
        .await?;
    log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await);

    // Re-fetch the server so the purge connects with the now-persisted new key.
    let server = service.get_server(team_id, server_id).await?;
    provisioning::bootstrap_rotation::purge_old_bootstrap_key(
        &state.db,
        &server,
        &current_public,
        cancel,
        on_event,
    )
    .await?;

    // Best-effort provider hygiene: register the new key, swap provider_ssh_key_id,
    // delete the old registered key. Non-fatal, the host is already secured.
    match service
        .rotate_provider_bootstrap_key(team_id, server_id, &new.public_openssh)
        .await
    {
        Ok(Some(blob_update)) => {
            log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await)
        }
        Ok(None) => {}
        Err(e) => {
            log::warn!("[Rotation] Server {server_id} provider bootstrap-key cleanup failed: {e}")
        }
    }
    Ok(())
}

/// Removes the managed and admin keys that a provisioning cut before its end left on
/// the host, over the initial credentials, then has fresh ones take their place in the
/// blob. The blob keeps the old ones until they are gone, so an interrupted removal is
/// done again whole.
pub(super) async fn retire_keys_phase<F>(
    state: &AppState,
    service: &ServerService,
    team_id: &str,
    server_id: &str,
    on_event: &mut F,
) -> std::result::Result<(), ServerError>
where
    F: FnMut(ProvisioningEvent),
{
    let server = service.get_server(team_id, server_id).await?;
    provisioning::retire_deployed_keys(&state.db, &server, on_event).await?;
    let blob_update = service.replace_retired_keys(team_id, server_id).await?;
    log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await);
    Ok(())
}

/// Removes the bootstrap key from a host that `admin` opens, then from the blob.
pub(super) async fn revoke_bootstrap_phase<F>(
    state: &AppState,
    service: &ServerService,
    team_id: &str,
    server_id: &str,
    on_event: &mut F,
) -> std::result::Result<(), ServerError>
where
    F: FnMut(ProvisioningEvent),
{
    let server = service.get_server(team_id, server_id).await?;
    provisioning::revoke_bootstrap_key(&state.db, &server, on_event).await?;
    let blob_update = service.forget_bootstrap_key(team_id, server_id).await?;
    log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await);
    Ok(())
}
