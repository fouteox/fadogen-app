use super::*;

/// `servers_needing_rotation` lists an exposed unprovisioned **cloud** server
/// (its root bootstrap key must be rotated against the host) only once it has
/// an IP to reach; a still-WaitingForIp one is skipped, and a manual server
/// (no bootstrap key) is never listed (it settles in-blob). [Phase D]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn servers_needing_rotation_includes_exposed_bootstrap_with_ip_only() {
    let (_dir, pool, team_id, secret) = setup().await;
    let team = TeamService::with_key(pool.clone(), secret.clone());
    let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));

    team.mutate_as_admin(&team_id, |p, _| {
        // Cloud, unprovisioned, has IP + bootstrap → listed (rotate over SSH).
        p.servers.push(cloud_server("cloud", 0, "203.0.113.5"));
        // Cloud, unprovisioned, no IP yet → skipped (nothing to connect to).
        p.servers.push(cloud_server("noip", 0, ""));
        // Manual, unprovisioned (no bootstrap key) → never listed (in-blob).
        let mut manual = cloud_server("manual", 0, "203.0.113.6");
        manual.provider = None;
        manual.integration_id = None;
        manual.provider_ssh_key_id = None;
        manual.initial_private_key = None;
        p.servers.push(manual);
        p.rotation_generation = 1;
        Ok(())
    })
    .await
    .expect("inject servers");

    assert_eq!(
        service.servers_needing_rotation(&team_id).await.unwrap(),
        vec!["cloud".to_string()],
        "only the reachable cloud server with an exposed bootstrap is listed"
    );
}

/// `persist_rotated_bootstrap` records the new bootstrap private key AND anchors
/// the old public key to purge, without advancing the generation: the server
/// stays exposed (and listed) until the purge + settle run. The settle then both
/// catches the server up AND clears the purge anchor, so a retry never orphans
/// the removed member's original root key, and a settled server carries no
/// anchor. [Phase D, purge anchor]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persist_rotated_bootstrap_anchors_old_key_then_settle_clears_it() {
    let (_dir, pool, team_id, secret) = setup().await;
    let team = TeamService::with_key(pool.clone(), secret.clone());
    let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));

    team.mutate_as_admin(&team_id, |p, _| {
        p.servers.push(cloud_server("cloud", 0, "203.0.113.5"));
        p.rotation_generation = 1;
        Ok(())
    })
    .await
    .expect("inject server");

    service
        .persist_rotated_bootstrap(
            &team_id,
            "cloud",
            "ssh-ed25519 OLDPUB".to_string(),
            "BOOTSTRAP-NEW".to_string(),
        )
        .await
        .expect("persist rotated bootstrap");

    let s = service.get_server(&team_id, "cloud").await.unwrap();
    assert_eq!(
        s.initial_private_key.as_deref(),
        Some("BOOTSTRAP-NEW"),
        "the new bootstrap key is persisted (the crash anchor)"
    );
    assert_eq!(
        s.previous_initial_public.as_deref(),
        Some("ssh-ed25519 OLDPUB"),
        "the old public key is anchored for a retry-safe purge"
    );
    assert!(s.rotation_in_progress);
    assert!(
        s.is_exposed(1),
        "persisting the new key does not settle the generation"
    );
    assert_eq!(
        service.servers_needing_rotation(&team_id).await.unwrap(),
        vec!["cloud".to_string()],
        "still listed for rotation until the purge + settle complete"
    );

    // Settle: catches the server up AND clears the purge anchor.
    let (needs_rerun, _) = service
        .complete_rotation(&team_id, "cloud", 1)
        .await
        .unwrap();
    assert!(!needs_rerun);
    let s = service.get_server(&team_id, "cloud").await.unwrap();
    assert!(!s.is_exposed(1), "settled to the current generation");
    assert_eq!(
        s.previous_initial_public, None,
        "the purge anchor is cleared on settle"
    );
}

/// `persist_rotated_keys` anchors the old managed/admin public keys (the keys it
/// must still purge) without advancing the generation; the settle then clears
/// the anchors. So an interrupted SSH purge never orphans a removed member's
/// keys on a retry, and a settled server carries no anchor. [Phase B purge
/// anchor, the identical defect the Phase D review surfaced]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persist_rotated_keys_anchors_old_keys_then_settle_clears_them() {
    let (_dir, pool, team_id, secret) = setup().await;
    let team = TeamService::with_key(pool.clone(), secret.clone());
    let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));

    team.mutate_as_admin(&team_id, |p, _| {
        let mut s = tunneled_server("prov", true, 0, false);
        s.tunnel = None;
        s.managed_public_key = Some("ssh-ed25519 OLD_M".to_string());
        s.admin_public_key = Some("ssh-ed25519 OLD_A".to_string());
        p.servers.push(s);
        p.rotation_generation = 1;
        Ok(())
    })
    .await
    .expect("inject server");

    let keys = RotatedKeys {
        managed_private_key: "NEW_M_PRIV".to_string(),
        managed_public_key: "ssh-ed25519 NEW_M".to_string(),
        admin_private_key: "NEW_A_PRIV".to_string(),
        admin_public_key: "ssh-ed25519 NEW_A".to_string(),
    };
    service
        .persist_rotated_keys(
            &team_id,
            "prov",
            "ssh-ed25519 OLD_M".to_string(),
            "ssh-ed25519 OLD_A".to_string(),
            keys,
        )
        .await
        .expect("persist rotated keys");

    let s = service.get_server(&team_id, "prov").await.unwrap();
    assert_eq!(s.managed_public_key.as_deref(), Some("ssh-ed25519 NEW_M"));
    assert_eq!(
        s.previous_managed_public.as_deref(),
        Some("ssh-ed25519 OLD_M"),
        "the old managed key is anchored for a retry-safe purge"
    );
    assert_eq!(
        s.previous_admin_public.as_deref(),
        Some("ssh-ed25519 OLD_A"),
        "the old admin key is anchored for a retry-safe purge"
    );
    assert!(s.is_exposed(1), "persisting new keys does not settle");

    service
        .complete_rotation(&team_id, "prov", 1)
        .await
        .unwrap();
    let s = service.get_server(&team_id, "prov").await.unwrap();
    assert!(!s.is_exposed(1), "settled to the current generation");
    assert_eq!(
        s.previous_managed_public, None,
        "the managed purge anchor is cleared on settle"
    );
    assert_eq!(
        s.previous_admin_public, None,
        "the admin purge anchor is cleared on settle"
    );
}

/// A server cut on the way is listed until its host is rid of the keys. Fresh ones
/// then take their place, and settle a server nothing else of which is live: a cloud
/// server still has its bootstrap key to rotate.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_keys_of_an_unfinished_host_are_replaced_once_they_left_it() {
    let (_dir, pool, team_id, secret) = setup().await;
    let team = TeamService::with_key(pool.clone(), secret.clone());
    let service = ServerService::new(TeamService::with_key(pool, secret));
    team.mutate_as_admin(&team_id, |p, _| {
        let mut custom = cloud_server("custom", 0, "203.0.113.5");
        custom.initial_private_key = None;
        p.servers = vec![custom, cloud_server("cloud", 0, "203.0.113.6")];
        for server in &mut p.servers {
            server.host_access = HostAccess::KeysDeployed;
        }
        p.rotation_generation = 1;
        Ok(())
    })
    .await
    .unwrap();
    let mut listed = service.servers_needing_rotation(&team_id).await.unwrap();
    listed.sort();
    assert_eq!(listed, ["cloud", "custom"]);

    for (id, settled) in [("custom", true), ("cloud", false)] {
        service.replace_retired_keys(&team_id, id).await.unwrap();
        let server = service.get_server(&team_id, id).await.unwrap();
        assert_eq!(server.host_access, HostAccess::Initial);
        assert_ne!(server.admin_public_key.as_deref(), Some("ADMINPUB"));
        assert_ne!(server.managed_public_key.as_deref(), Some("PUB"));
        assert_eq!(server.is_exposed(1), !settled, "{id}");
    }
    assert_eq!(
        service.servers_needing_rotation(&team_id).await.unwrap(),
        ["cloud"]
    );
}

/// `admin` opens the server whatever cut its first run, so its bootstrap key goes
/// for good once the host refuses it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revoked_bootstrap_key_leaves_the_blob_with_its_purge_anchor() {
    let (_dir, pool, team_id, secret) = setup().await;
    let team = TeamService::with_key(pool.clone(), secret.clone());
    let service = ServerService::new(TeamService::with_key(pool, secret));
    team.mutate_as_admin(&team_id, |p, _| {
        let mut cloud = cloud_server("cloud", 0, "203.0.113.6");
        cloud.host_access = HostAccess::Admin;
        cloud.previous_initial_public = Some("ssh-ed25519 OLD".to_string());
        p.servers.push(cloud);
        Ok(())
    })
    .await
    .unwrap();

    service
        .forget_bootstrap_key(&team_id, "cloud")
        .await
        .unwrap();

    let server = service.get_server(&team_id, "cloud").await.unwrap();
    assert!(!server.has_exposed_bootstrap() && server.previous_initial_public.is_none());
    assert!(server.has_admin_access());
}
