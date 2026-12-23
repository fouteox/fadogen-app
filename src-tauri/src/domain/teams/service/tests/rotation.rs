use super::*;

// ---- Generation model: removal advances the generation; exposure is derived ----

/// A removal advances the generation and exposes every credential behind it:
/// integration tokens and provisioned servers stay exposed (rotated elsewhere),
/// while an unprovisioned server is regenerated in-blob and caught up.
#[test]
fn removal_advances_generation_and_handles_servers() {
    let mut p = payload(vec![integration("tok", 0)]);
    p.servers.push(server("prov", true, 0));
    p.servers.push(server("unprov", false, 0));
    let old_unprov_key = p.servers[1].admin_private_key.clone();

    TeamService::record_member_removal(&mut p).unwrap();

    assert_eq!(p.rotation_generation, 1);
    assert!(
        p.integrations[0].is_exposed(1),
        "the token is exposed by the removal"
    );
    let prov = p.servers.iter().find(|s| s.id == "prov").unwrap();
    assert!(
        prov.is_exposed(1),
        "a provisioned server stays exposed (rotated over SSH)"
    );
    let unprov = p.servers.iter().find(|s| s.id == "unprov").unwrap();
    assert!(
        !unprov.is_exposed(1),
        "an unprovisioned server is regenerated and caught up"
    );
    assert_eq!(unprov.rotated_generation, 1);
    assert!(
        unprov.admin_private_key != old_unprov_key,
        "its in-blob keys were regenerated"
    );
}

/// A run that was cut on the way may have authorized the keys on the host. The
/// blob keeps them, and the server stays exposed, until they are removed there:
/// replacing them in the blob alone would forget which ones a removed member holds.
#[test]
fn removal_keeps_the_keys_a_host_may_hold_until_they_leave_it() {
    for access in [HostAccess::KeysDeployed, HostAccess::Admin] {
        let mut custom = server("custom", false, 0);
        custom.password = Some("pw".to_string());
        let mut cloud = server("cloud", false, 0);
        cloud.initial_private_key = Some("BOOTSTRAP".to_string());
        let mut p = payload(vec![]);
        p.servers = vec![custom, cloud];
        for server in &mut p.servers {
            server.status = ServerStatus::Failed;
            server.host_access = access;
        }
        let before = p.servers.clone();

        TeamService::record_member_removal(&mut p).unwrap();

        assert_eq!(p.servers, before, "{access:?}");
        assert!(p.servers.iter().all(|s| s.is_exposed(1)), "{access:?}");
    }
}

/// A NEW removal re-exposes an already-settled credential: the generation only
/// ever grows, so a freshly-rotated (`Done`) credential a removed member may
/// have synced is rotated again, there is no LWW "re-flag" that can no-op.
/// [scenario #2]
#[test]
fn a_new_removal_re_exposes_a_settled_credential() {
    let mut p = payload(vec![integration("tok", 1)]);
    p.rotation_generation = 1;
    p.servers.push(server("prov", true, 1)); // settled at gen 1
    assert!(!p.servers[0].is_exposed(1) && !p.integrations[0].is_exposed(1));

    TeamService::record_member_removal(&mut p).unwrap();

    assert_eq!(p.rotation_generation, 2);
    assert!(p.servers[0].is_exposed(2), "the server re-exposes");
    assert!(p.integrations[0].is_exposed(2), "the token re-exposes");
}

/// The merge reconcile regenerates an unprovisioned server that arrives exposed
/// (created concurrently with the removal). Also closes #1: exposure is the
/// generation comparison, with no flag an acknowledge could clear to gate it.
/// [scenario S1 core]
#[test]
fn reconcile_regenerates_a_merged_in_unprovisioned_server() {
    let mut p = payload(vec![]);
    p.rotation_generation = 1;
    p.servers.push(server("X", false, 0)); // born gen 0, exposed at gen 1
    let exposed_key = p.servers[0].admin_private_key.clone();

    TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

    assert!(!p.servers[0].is_exposed(1));
    assert_eq!(p.servers[0].rotated_generation, 1);
    assert!(p.servers[0].admin_private_key != exposed_key);
}

/// The merge reconcile regenerates an exposed unprovisioned server's SSH keys
/// but does NOT settle one whose tunnel is **materialized**: its live connector
/// token (a removed member decrypted it) can only be torn down at Cloudflare by
/// the background task, so it stays exposed for it. [scenario K]
#[test]
fn reconcile_does_not_settle_a_materialized_tunnel_server() {
    use crate::domain::teams::model::ServerTunnel;
    let mut p = payload(vec![]);
    p.rotation_generation = 1;
    let mut s = server("mat", false, 0); // unprovisioned, born gen 0, exposed at 1
    s.tunnel = Some(ServerTunnel {
        integration_id: "int-cf".to_string(),
        zone_id: "z".to_string(),
        zone_name: "example.com".to_string(),
        ssh_subdomain: "ssh".to_string(),
        tunnel_id: Some("tid".to_string()),
        tunnel_token: Some("tok".to_string()),
        dns_record_id: Some("rec".to_string()),
        previous_tunnel_id: None,
        previous_tunnel_token: None,
    });
    let old_key = s.admin_private_key.clone();
    p.servers.push(s);

    TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

    // SSH keys are still regenerated (the removed member decrypted them too)…
    assert!(p.servers[0].admin_private_key != old_key);
    // …but the server is NOT settled, its materialized tunnel token is still
    // live and the background task must tear it down first.
    assert!(
        p.servers[0].is_exposed(1),
        "a materialized-tunnel server stays exposed for the tunnel-teardown task"
    );
    assert_eq!(p.servers[0].rotated_generation, 0);
}

/// The merge reconcile regenerates an exposed unprovisioned **cloud** server's
/// managed/admin keys but does NOT settle one whose **bootstrap key**
/// (`initial_private_key`, authorized in root's account on the live VPS) is
/// still present: that key can only be revoked over the network by the
/// background task, so the server stays exposed for it. The bootstrap key
/// itself is preserved in-blob (provisioning needs it / the network rotation
/// reads it). [Phase D, residual #6 bootstrap]
#[test]
fn reconcile_does_not_settle_an_exposed_bootstrap_server() {
    let mut p = payload(vec![]);
    p.rotation_generation = 1;
    // Unprovisioned cloud server: bootstrap key present, born gen 0, exposed.
    let mut s = server("cloud", false, 0);
    s.provider = Some(IntegrationType::DigitalOcean);
    s.initial_private_key = Some("BOOTSTRAP-OLD".to_string());
    let old_admin = s.admin_private_key.clone();
    p.servers.push(s);

    TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

    // The (not-yet-deployed) managed/admin keys are still regenerated…
    assert!(p.servers[0].admin_private_key != old_admin);
    // …the bootstrap key is left for the network rotation to read & rotate…
    assert_eq!(
        p.servers[0].initial_private_key.as_deref(),
        Some("BOOTSTRAP-OLD"),
        "the bootstrap key is never regenerated in-blob"
    );
    // …and the server stays exposed for the background bootstrap rotation.
    assert!(
        p.servers[0].is_exposed(1),
        "an exposed-bootstrap server stays exposed for the network task"
    );
    assert_eq!(p.servers[0].rotated_generation, 0);
}

/// A manual unprovisioned server (no bootstrap key, agent or password auth)
/// has nothing deployed on a host, so the reconcile regenerates its
/// managed/admin keys AND settles it in-blob: there is no live SSH key to
/// revoke over the network. (Its `password`/`sudo_password`, if any, are the
/// user's own credential, a documented Phase D residual, not auto-rotated.)
#[test]
fn reconcile_settles_a_manual_unprovisioned_server() {
    let mut p = payload(vec![]);
    p.rotation_generation = 1;
    let mut s = server("manual", false, 0); // provider None, no initial_private_key
    s.password = Some("hunter2".to_string());
    s.sudo_password = Some("hunter2".to_string());
    let old_admin = s.admin_private_key.clone();
    p.servers.push(s);

    TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

    assert!(p.servers[0].admin_private_key != old_admin);
    assert!(
        !p.servers[0].is_exposed(1),
        "a manual server with nothing deployed settles in-blob"
    );
    assert_eq!(p.servers[0].rotated_generation, 1);
}

/// The merge reconcile leaves a PROVISIONED exposed server for the SSH rotation
/// (it must not regenerate in-blob keys that aren't on the host).
#[test]
fn reconcile_leaves_provisioned_servers_for_ssh() {
    let mut p = payload(vec![]);
    p.rotation_generation = 1;
    p.servers.push(server("prov", true, 0));
    let key = p.servers[0].admin_private_key.clone();

    TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

    assert!(
        p.servers[0].is_exposed(1),
        "still exposed; rotated over SSH, not in-blob"
    );
    assert_eq!(p.servers[0].admin_private_key, key);
}

/// A server born at the current generation (added by a remaining admin AFTER
/// the removal) is never falsely rotated, exposure is the generation
/// comparison, not a window flag, so it is independent of the merge path.
/// [scenario #10]
#[test]
fn reconcile_never_over_rotates_a_server_born_at_the_current_generation() {
    let mut p = payload(vec![]);
    p.rotation_generation = 1;
    p.servers.push(server("born-now", false, 1)); // rotated_generation == gen
    let key = p.servers[0].admin_private_key.clone();

    TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

    assert!(!p.servers[0].is_exposed(1));
    assert_eq!(
        p.servers[0].admin_private_key, key,
        "a born-current server is not regenerated"
    );
}

/// A server being provisioned is skipped by the reconcile so the regenerated
/// keys can never diverge from the ones provisioning is deploying to the host.
/// [scenario #4]
#[test]
fn reconcile_skips_a_server_being_provisioned() {
    let mut p = payload(vec![]);
    p.rotation_generation = 1;
    let mut s = server("provisioning", false, 0);
    s.status = ServerStatus::Provisioning;
    p.servers.push(s);
    let key = p.servers[0].admin_private_key.clone();

    TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

    assert_eq!(
        p.servers[0].admin_private_key, key,
        "mid-provisioning keys are left intact"
    );
    assert!(
        p.servers[0].is_exposed(1),
        "it stays exposed (SSH-rotated after provisioning)"
    );
}
