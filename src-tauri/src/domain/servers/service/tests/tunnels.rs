use super::*;

/// The crash-anchored cutover lifecycle: a removal exposes a tunneled
/// provisioned server; `persist_rotated_tunnel` captures the old id/token into
/// `previous_*` without advancing the generation (still exposed, still listed);
/// `complete_rotation` settles the generation AND clears the crash anchor (no
/// longer exposed, no longer listed).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persist_then_complete_drives_the_tunnel_cutover() {
    let (_dir, pool, team_id, secret) = setup().await;
    let team = TeamService::with_key(pool.clone(), secret.clone());
    let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));

    // A tunneled provisioned server born at gen 0…
    team.mutate_as_admin(&team_id, |p, _| {
        p.servers.push(tunneled_server("srv-1", true, 0, true));
        Ok(())
    })
    .await
    .expect("inject server");
    // …a removal advances the generation, exposing it.
    team.mutate_as_admin(&team_id, |p, _| {
        p.rotation_generation += 1;
        Ok(())
    })
    .await
    .expect("bump generation");

    assert_eq!(
        service.servers_needing_rotation(&team_id).await.unwrap(),
        vec!["srv-1".to_string()],
        "the exposed provisioned tunneled server is listed for rotation"
    );

    // Persist the replacement tunnel, captures the old as the crash anchor and
    // does NOT advance the generation (the cutover isn't done).
    service
        .persist_rotated_tunnel(
            &team_id,
            "srv-1",
            "new-id".to_string(),
            "new-tok".to_string(),
        )
        .await
        .expect("persist rotated tunnel");
    let s = service.get_server(&team_id, "srv-1").await.unwrap();
    let t = s.tunnel.as_ref().unwrap();
    assert_eq!(t.tunnel_id.as_deref(), Some("new-id"));
    assert_eq!(t.tunnel_token.as_deref(), Some("new-tok"));
    assert_eq!(t.previous_tunnel_id.as_deref(), Some("old-id"));
    assert_eq!(t.previous_tunnel_token.as_deref(), Some("old-tok"));
    assert!(s.rotation_in_progress);
    assert!(s.is_exposed(1), "still exposed until the cutover settles");

    // Settle: advances the generation AND clears the crash anchor.
    let (needs_rerun, _) = service
        .complete_rotation(&team_id, "srv-1", 1)
        .await
        .unwrap();
    assert!(!needs_rerun);
    let s = service.get_server(&team_id, "srv-1").await.unwrap();
    assert!(!s.is_exposed(1), "settled to the current generation");
    let t = s.tunnel.as_ref().unwrap();
    assert_eq!(t.previous_tunnel_id, None, "crash anchor cleared on settle");
    assert_eq!(t.previous_tunnel_token, None);
    assert!(!s.rotation_in_progress);
    assert!(
        service
            .servers_needing_rotation(&team_id)
            .await
            .unwrap()
            .is_empty(),
        "a settled server no longer needs rotation"
    );
}

/// `complete_rotation` never regresses a server to a LOWER generation: a stale
/// rotation finishing with an old `target_generation` after a concurrent removal
/// already settled the server higher must not pull it back to exposed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn complete_rotation_is_monotonic() {
    let (_dir, pool, team_id, secret) = setup().await;
    let team = TeamService::with_key(pool.clone(), secret.clone());
    let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));

    team.mutate_as_admin(&team_id, |p, _| {
        // Already settled at generation 2…
        p.servers.push(tunneled_server("srv", true, 2, true));
        p.rotation_generation = 3; // …team advanced to 3 (exposed).
        Ok(())
    })
    .await
    .expect("inject server");

    // A stale rotation completing to target 1 must keep the higher generation.
    let (needs_rerun, _) = service.complete_rotation(&team_id, "srv", 1).await.unwrap();
    assert!(
        needs_rerun,
        "the team is at gen 3 > target 1, so a re-run is needed"
    );
    let s = service.get_server(&team_id, "srv").await.unwrap();
    assert_eq!(
        s.rotated_generation, 2,
        "complete_rotation never regresses the generation"
    );
}

/// `servers_needing_rotation` lists an exposed **unprovisioned** server only
/// when its tunnel is materialized (its live connector token must be torn
/// down), never a tunnel-less one (handled in-blob) nor one mid-provisioning.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn servers_needing_rotation_includes_only_materialized_unprovisioned() {
    let (_dir, pool, team_id, secret) = setup().await;
    let team = TeamService::with_key(pool.clone(), secret.clone());
    let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));

    team.mutate_as_admin(&team_id, |p, _| {
        // Unprovisioned + materialized tunnel → listed (token to tear down).
        p.servers.push(tunneled_server("mat", false, 0, true));
        // Unprovisioned + no materialized tunnel → never listed (in-blob).
        let mut bare = tunneled_server("bare", false, 0, false);
        bare.tunnel = None;
        p.servers.push(bare);
        // Mid-provisioning + materialized → skipped (don't race the run).
        let mut provisioning = tunneled_server("provisioning", false, 0, true);
        provisioning.status = ServerStatus::Provisioning;
        p.servers.push(provisioning);
        // Expose them all.
        p.rotation_generation = 1;
        Ok(())
    })
    .await
    .expect("inject servers");

    assert_eq!(
        service.servers_needing_rotation(&team_id).await.unwrap(),
        vec!["mat".to_string()],
        "only the unprovisioned materialized-tunnel server is listed"
    );
}

/// The Cloudflare integration of a tunnel is a linked integration: the deletion dialog
/// lists the server, and the deletion is refused, since nothing else could rotate the
/// tunnel, withdraw its sites or remove it. A tunnel still to be created counts too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_integration_that_manages_a_tunnel_is_kept_until_its_server_goes() {
    use crate::domain::integrations::model::ServerStrategy;
    use crate::domain::integrations::service::IntegrationService;
    use crate::domain::teams::model::Integration;

    for materialized in [true, false] {
        let (_dir, pool, team_id, secret) = setup().await;
        let team = || TeamService::with_key(pool.clone(), secret.clone());
        team()
            .mutate_as_admin(&team_id, |payload, _| {
                payload.integrations.push(Integration {
                    id: "int-cf".into(),
                    provider: IntegrationType::Cloudflare,
                    credentials: r#"{"type":"bearer_token","token":"cf-token"}"#.into(),
                    created_at: "2025-01-01T00:00:00Z".into(),
                    rotated_generation: 0,
                    rotation: None,
                });
                payload
                    .servers
                    .push(tunneled_server("web", materialized, 0, materialized));
                Ok(())
            })
            .await
            .unwrap();
        let servers = ServerService::new(team());
        let integrations = IntegrationService::new(team());

        let linked = servers
            .get_servers_for_integration(&team_id, "int-cf")
            .await
            .unwrap();
        let linked: Vec<_> = linked.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(linked, ["web"]);
        for strategy in [
            ServerStrategy::None,
            ServerStrategy::Detach,
            ServerStrategy::Delete,
        ] {
            let refused = integrations
                .delete_integration(&team_id, "int-cf", strategy)
                .await;
            assert!(refused.is_err_and(|e| e.to_string().contains("tunnel of this integration")));
        }
        servers
            .cloudflare_creds_for_tunnel(&team_id, "web")
            .await
            .expect("the tunnel is still manageable");

        team()
            .mutate_as_admin(&team_id, |payload, _| {
                payload.servers.clear();
                Ok(())
            })
            .await
            .unwrap();
        integrations
            .delete_integration(&team_id, "int-cf", ServerStrategy::None)
            .await
            .expect("no server depends on it any more");
    }
}
