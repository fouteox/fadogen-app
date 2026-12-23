use super::*;

/// Runs one full rotation of a server's SSH keypairs, recording the lifecycle in
/// the blob (`InProgress` → `Done` / `Failed`) and broadcasting each transition so
/// the rotation guide updates live for every member. The run guard is held for the
/// whole function and released on return.
///
/// Single-flighted through the shared provisioning slot: if a provision, reprovision,
/// deployment or secret publication is running for this server, this run starts again
/// once that run releases the slot; if another rotation is, this run is skipped, as
/// that rotation covers the server. Cancellable via [`cancel_provisioning`] (shared
/// token map).
///
/// Returns `target_generation`, which the caller read before the run, once the run held
/// the slot, so that the caller can check, after the slot is released, whether a removal
/// advanced the team past it, or `None` when another run covers the server.
pub(super) async fn rotate_server_inner(
    app: &AppHandle,
    team_id: &str,
    secret_key: &str,
    server_id: &str,
    target_generation: u64,
) -> Option<u64> {
    let state = app.state::<AppState>();

    // Reserve the shared run slot first. When a provisioning run, a deployment or a
    // secret publication holds it, this rotation starts again once that run releases
    // the slot, so a removal landing meanwhile still gets rotated. Another rotation in
    // flight already covers the server.
    let restart = {
        let app = app.clone();
        let (team_id, secret_key, server_id) = (
            team_id.to_string(),
            secret_key.to_string(),
            server_id.to_string(),
        );
        move || {
            spawn_rotation(
                &app,
                team_id,
                secret_key,
                server_id,
                RotationTrigger::Request,
            );
        }
    };
    let Some((_run_guard, cancel)) =
        ProvisioningGuard::register_rotation(&state.provisioning, server_id, restart)
    else {
        log::info!("[Rotation] Server {server_id} is busy; skipped or waiting for its run");
        return None;
    };
    state.rotation_attempts.record(server_id, target_generation);

    let service = ServerService::new(TeamService::with_key(
        state.db.clone(),
        secret_key.to_string(),
    ));

    let server = match service.get_server(team_id, server_id).await {
        Ok(server) => server,
        Err(e) => {
            mark_rotation_failed(&state, &service, team_id, server_id, &e.to_string()).await;
            return Some(target_generation);
        }
    };
    // A settled server needs nothing. Otherwise it is rotated over the network
    // when `admin` opens it (SSH keys, plus the tunnel connector token if
    // tunneled) or when it still has a secret live on a host/edge before that: the
    // keys a run cut on the way deployed (they must be removed), a materialized
    // tunnel (its connector token must be torn down) or a cloud bootstrap key
    // (root's authorized_keys must be rotated). A server with nothing deployed is
    // regenerated in-blob at removal/merge.
    if !server.is_exposed(target_generation) {
        return Some(target_generation);
    }
    let admin_access = server.has_admin_access();
    let has_deployed_keys = server.has_deployed_keys();
    let has_materialized_tunnel = server.has_materialized_tunnel();
    let has_exposed_bootstrap = server.has_exposed_bootstrap();
    if !has_deployed_keys && !has_materialized_tunnel && !has_exposed_bootstrap {
        return Some(target_generation);
    }

    // Flag in-progress so the UI and peers see the rotation start.
    match service.mark_rotation_in_progress(team_id, server_id).await {
        Ok(blob_update) => {
            log_unsynchronized(broadcast_and_notify(&state, team_id, Some(blob_update)).await)
        }
        Err(e) => {
            log::warn!("[Rotation] Failed to flag server {server_id} in-progress: {e}");
            return Some(target_generation);
        }
    }

    let emitter = state.emitter.clone();
    let event_server_id = server_id.to_string();
    let mut on_event = move |event| match event {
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
    };

    // Only the initial credentials open the host: the rotation depends on which
    // secret is live where.
    if !admin_access {
        // Custom server with only a materialized tunnel (no bootstrap key): there
        // is no host to redeploy a connector on, so tear the exposed tunnel down at
        // Cloudflare. `dematerialize_tunnel` settles the server atomically (to the
        // generation read under the same blob lock) once the token is dead, so a
        // concurrent removal landing during the slow teardown can't strand it;
        // afterwards it is a plain unprovisioned, tunnel-less server that the
        // in-blob regeneration path owns. The next provisioning re-materializes a
        // fresh tunnel born at the current generation.
        if has_materialized_tunnel && !has_exposed_bootstrap && !has_deployed_keys {
            on_event(ProvisioningEvent::Progress(
                "Tearing down the exposed Cloudflare tunnel…".to_string(),
            ));
            match service.dematerialize_tunnel(team_id, server_id).await {
                Ok(blob_update) => {
                    log_unsynchronized(
                        broadcast_and_notify(&state, team_id, Some(blob_update)).await,
                    );
                    log::info!("[Rotation] Server {server_id} tunnel torn down");
                }
                Err(e) => {
                    log::warn!("[Rotation] Server {server_id} tunnel teardown failed: {e}");
                    mark_rotation_failed(&state, &service, team_id, server_id, &e.to_string())
                        .await;
                }
            }
            return Some(target_generation);
        }

        // The initial credentials still open the host directly (it isn't hardened
        // until `admin` was proven to open it). If a half-finished provisioning also
        // materialized a tunnel, tear that down first (without settling, the
        // bootstrap and tunnel settle together below, with the same re-run
        // semantics, so a removal advancing the generation mid-rotation re-runs the
        // whole thing instead of marking the server settled while a just-removed
        // member still holds the freshly deployed root key). Then remove the keys
        // that provisioning deployed, rotate a cloud server's exposed bootstrap key
        // and settle.
        if has_materialized_tunnel {
            on_event(ProvisioningEvent::Progress(
                "Tearing down the exposed Cloudflare tunnel…".to_string(),
            ));
            match service
                .teardown_materialized_tunnel(team_id, server_id)
                .await
            {
                Ok(blob_update) => log_unsynchronized(
                    broadcast_and_notify(&state, team_id, Some(blob_update)).await,
                ),
                Err(e) => {
                    log::warn!("[Rotation] Server {server_id} tunnel teardown failed: {e}");
                    mark_rotation_failed(&state, &service, team_id, server_id, &e.to_string())
                        .await;
                    return Some(target_generation);
                }
            }
        }

        if has_deployed_keys
            && let Err(e) =
                retire_keys_phase(&state, &service, team_id, server_id, &mut on_event).await
        {
            log::warn!("[Rotation] Server {server_id} key removal failed: {e}");
            mark_rotation_failed(&state, &service, team_id, server_id, &e.to_string()).await;
            return Some(target_generation);
        }
        // Without a bootstrap key, the removal above settled the server.
        if !has_exposed_bootstrap {
            return Some(target_generation);
        }

        if let Err(e) =
            rotate_bootstrap_phase(&state, &service, team_id, server_id, &cancel, &mut on_event)
                .await
        {
            log::warn!("[Rotation] Server {server_id} bootstrap rotation failed: {e}");
            mark_rotation_failed(&state, &service, team_id, server_id, &e.to_string()).await;
            return Some(target_generation);
        }

        settle_rotation(&state, &service, team_id, server_id, target_generation).await;
        return Some(target_generation);
    }

    // A prior tunnel rotation interrupted *after* persisting the replacement tunnel
    // left the crash anchor (`previous_tunnel_id`) set. The host may then be
    // reachable only THROUGH the half-swapped tunnel, so the SSH phase (which
    // connects over it) can't run until the tunnel reconcile repoints DNS to a live
    // connector. Hence the phase order flips by reachability:
    //  - fresh: SSH first (reachable via the current tunnel/direct), then the tunnel.
    //  - resume mid-cutover: reconcile the tunnel first (restores reachability), THEN
    //    SSH, which also revokes any key a removal exposed since the cutover began.
    // Either way the generation is settled only AFTER both the SSH purge and the
    // tunnel cutover succeed, so a settle never advances past a still-live key.
    let mid_tunnel_cutover = server
        .tunnel
        .as_ref()
        .is_some_and(|t| t.previous_tunnel_id.is_some());

    let outcome = if mid_tunnel_cutover {
        match rotate_tunnel_phase(
            &state,
            &service,
            team_id,
            server_id,
            target_generation,
            &cancel,
            &mut on_event,
        )
        .await
        {
            Ok(()) => {
                run_ssh_rotation(&state, &service, team_id, server_id, &cancel, &mut on_event).await
            }
            Err(e) => Err(e),
        }
    } else {
        match run_ssh_rotation(&state, &service, team_id, server_id, &cancel, &mut on_event).await {
            Ok(()) if has_materialized_tunnel => {
                rotate_tunnel_phase(
                    &state,
                    &service,
                    team_id,
                    server_id,
                    target_generation,
                    &cancel,
                    &mut on_event,
                )
                .await
            }
            other => other,
        }
    };

    // A server cut before the end of its first run may still let the bootstrap key
    // in as root. `admin` opens the host from now on, so that key only leaves.
    let outcome = match outcome {
        Ok(()) if has_exposed_bootstrap => {
            revoke_bootstrap_phase(&state, &service, team_id, server_id, &mut on_event).await
        }
        other => other,
    };

    if let Err(e) = outcome {
        log::warn!("[Rotation] Server {server_id} rotation failed: {e}");
        mark_rotation_failed(&state, &service, team_id, server_id, &e.to_string()).await;
        return Some(target_generation);
    }

    // Settle by advancing the server to the generation this run targeted, the
    // single point that advances the generation, reached only after BOTH the SSH
    // purge and (if tunneled) the tunnel cutover succeeded. If a removal advanced
    // the team generation while we rotated, the just-rotated credentials are already
    // exposed to the newly removed member, so the caller sees the advanced generation
    // once the slot is released and rotates again.
    settle_rotation(&state, &service, team_id, server_id, target_generation).await;
    Some(target_generation)
}

/// Advances a server to `target_generation` (clearing the in-progress/error hints
/// and the tunnel crash-anchor) and broadcasts it, the single settle point shared
/// by the provisioned and the unprovisioned (tunnel / bootstrap) rotation paths. A
/// member removal that advanced the team generation during the rotation is left to
/// the caller, which re-reads the generation once the slot is released.
async fn settle_rotation(
    state: &AppState,
    service: &ServerService,
    team_id: &str,
    server_id: &str,
    target_generation: u64,
) {
    match service
        .complete_rotation(team_id, server_id, target_generation)
        .await
    {
        Ok((needs_rerun, blob_update)) => {
            log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await);
            if !needs_rerun {
                log::info!("[Rotation] Server {server_id} rotated");
            }
        }
        Err(e) => {
            // The cutover succeeded but recording it failed (transient blob error).
            // Surface it as a retryable failure (clears the in-progress spinner and
            // broadcasts a re-trigger) instead of leaving the server stuck; the
            // crash anchor, if any, drives the idempotent reconcile on retry.
            log::warn!("[Rotation] Server {server_id} rotated but completing state failed: {e}");
            mark_rotation_failed(state, service, team_id, server_id, &e.to_string()).await;
        }
    }
}

/// Records a failed rotation (retryable) in the blob and broadcasts it.
async fn mark_rotation_failed(
    state: &AppState,
    service: &ServerService,
    team_id: &str,
    server_id: &str,
    error: &str,
) {
    match service
        .fail_rotation(team_id, server_id, error.to_string())
        .await
    {
        Ok(blob_update) => {
            log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await)
        }
        Err(e) => log::warn!("[Rotation] Failed to flag server {server_id} as failed: {e}"),
    }
}
