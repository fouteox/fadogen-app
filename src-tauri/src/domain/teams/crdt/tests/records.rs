use super::*;

/// Snapshot → hydrate must reproduce the payload faithfully, secrets and all.
#[test]
fn roundtrip_preserves_every_field() {
    let p = payload();
    let snap = snapshot_from_payload(&p).unwrap();
    let back = hydrate(&snap).unwrap();

    assert_eq!(back.name, p.name);
    assert_eq!(back.description, p.description);
    assert_eq!(back.topic_id, p.topic_id);
    assert_eq!(back.servers, p.servers);
    assert_eq!(back.integrations, p.integrations);
    assert_eq!(back.members, p.members);
}

/// The rotation GENERATIONS (the source of truth) survive a snapshot
/// round-trip, the team counter, the per-credential `rotated_generation`, plus
/// the server `rotation_in_progress` / `rotation_error` hints. The derived
/// `rotation` status is intentionally NOT persisted (recomputed at the IPC
/// boundary), so it stays `None` through the CRDT.
#[test]
fn roundtrip_preserves_rotation_generations() {
    use crate::domain::teams::model::RotationStatus;
    let mut p = payload();
    p.rotation_generation = 3;
    p.integrations[0].rotated_generation = 2;
    p.servers[0].rotated_generation = 1;
    p.servers[0].rotation_in_progress = true;
    p.servers[0].rotation_error = Some("verify failed".to_string());
    // A derived value set on the input must NOT be persisted.
    p.servers[0].rotation = Some(RotationStatus::Failed);

    let back = hydrate(&snapshot_from_payload(&p).unwrap()).unwrap();
    assert_eq!(back.rotation_generation, 3);
    assert_eq!(back.integrations[0].rotated_generation, 2);
    assert_eq!(back.servers[0].rotated_generation, 1);
    assert!(back.servers[0].rotation_in_progress);
    assert_eq!(
        back.servers[0].rotation_error.as_deref(),
        Some("verify failed")
    );
    assert_eq!(
        back.servers[0].rotation, None,
        "the derived rotation status is never stored in the CRDT"
    );
}

/// Concurrent removals on two branches ACCUMULATE the generation counter
/// (1 + 1 = 2) instead of colliding under LWW, the property that lets a
/// credential rotated between two concurrent removals re-expose on merge.
#[test]
fn concurrent_removals_accumulate_the_generation() {
    let base = snapshot_from_payload(&payload()).unwrap(); // generation 0

    // Branch A: one removal → generation 1.
    let mut pa = hydrate(&base).unwrap();
    pa.rotation_generation += 1;
    let snap_a = apply_onto(&base, &pa).unwrap();

    // Branch B (concurrent): one removal → generation 1.
    let mut pb = hydrate(&base).unwrap();
    pb.rotation_generation += 1;
    let snap_b = apply_onto(&base, &pb).unwrap();

    let merged = hydrate(&merge_complete(&snap_a, &snap_b)).unwrap();
    assert_eq!(
        merged.rotation_generation, 2,
        "two concurrent removals must advance the generation by two"
    );
}

/// A nested `ServerTunnel` (object stored as a single Loro value, with its own
/// Option fields) round-trips faithfully.
#[test]
fn roundtrip_preserves_nested_tunnel() {
    use crate::domain::teams::model::ServerTunnel;
    let mut p = payload();
    p.servers[0].tunnel = Some(ServerTunnel {
        integration_id: "i1".to_string(),
        zone_id: "zone".to_string(),
        zone_name: "example.com".to_string(),
        ssh_subdomain: "ssh".to_string(),
        tunnel_id: Some("tid".to_string()),
        tunnel_token: Some("secret-token".to_string()),
        dns_record_id: None,
        previous_tunnel_id: None,
        previous_tunnel_token: None,
    });
    let back = hydrate(&snapshot_from_payload(&p).unwrap()).unwrap();
    assert_eq!(back.servers[0].tunnel, p.servers[0].tunnel);
}

/// None scalars round-trip as None (written as a Loro null leaf).
#[test]
fn roundtrip_handles_none_scalars() {
    let mut p = payload();
    p.description = None;
    p.topic_id = None;
    let back = hydrate(&snapshot_from_payload(&p).unwrap()).unwrap();
    assert_eq!(back.description, None);
    assert_eq!(back.topic_id, None);
}

/// Applying onto an existing snapshot is incremental and faithful.
#[test]
fn apply_onto_updates_and_deletes() {
    let base = snapshot_from_payload(&payload()).unwrap();

    let mut target = payload();
    target.name = "Renamed".to_string();
    target.servers.push(server("s2", "Server 2"));
    target.integrations.clear(); // delete i1

    let back = hydrate(&apply_onto(&base, &target).unwrap()).unwrap();
    assert_eq!(back.name, "Renamed");
    assert_eq!(back.servers.len(), 2);
    assert!(back.integrations.is_empty());
}

#[test]
fn retired_integrations_survive_stale_writes_and_refuse_changed_providers() {
    use crate::domain::teams::model::RetiredIntegration;
    let mut current = payload();
    current.retired_integrations.push(RetiredIntegration {
        id: "retired".into(),
        provider: IntegrationType::Hetzner,
    });
    let base = snapshot_from_payload(&current).unwrap();
    let stale = apply_onto(&base, &payload()).unwrap();
    let retained = hydrate(&stale).unwrap().retired_integrations;
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].id, "retired");
    assert_eq!(retained[0].provider, IntegrationType::Hetzner);
    current.retired_integrations[0].provider = IntegrationType::Vultr;
    assert!(matches!(
        apply_onto(&stale, &current),
        Err(TeamError::Crdt(_))
    ));
}

#[test]
fn identical_zones_belong_to_distinct_servers() {
    let mut team = payload();
    let mut second = server("s2", "Second");
    second.dns_providers.push(dns01("second.example.org"));
    team.servers.push(second);
    let snap = snapshot_from_payload(&team).unwrap();
    let servers = hydrate(&snap).unwrap().servers;
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0].dns_providers, vec![dns01("example.com")]);
    assert_eq!(
        servers[1].dns_providers,
        vec![dns01("example.com"), dns01("second.example.org")]
    );
}
